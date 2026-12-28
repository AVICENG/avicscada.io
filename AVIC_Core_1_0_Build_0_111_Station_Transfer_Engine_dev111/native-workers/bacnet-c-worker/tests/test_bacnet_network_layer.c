#include "bacnet_network_layer.h"

#include "bacnet/npdu.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    unsigned sends;
    BACNET_ADDRESS destination;
    uint8_t npdu[AVIC_BACNET_NETWORK_LAYER_MAX_PDU];
    uint16_t npdu_length;
    BACNET_ADDRESS first_destination;
    uint8_t first_npdu[512];
    uint16_t first_npdu_length;
} capture_t;

typedef struct {
    unsigned attempts;
    unsigned sends;
    int fail;
} send_failure_capture_t;

static int capture_send_with_failure(
    void *context, const BACNET_ADDRESS *destination,
    const uint8_t *npdu, uint16_t npdu_length)
{
    send_failure_capture_t *capture = (send_failure_capture_t *)context;
    assert(capture != NULL);
    assert(destination != NULL);
    assert(npdu != NULL);
    (void)npdu_length;
    capture->attempts++;
    if (capture->fail) return 0;
    capture->sends++;
    return 1;
}

typedef struct {
    unsigned deliveries;
    BACNET_ADDRESS source;
} delivery_capture_t;

static int capture_send(
    void *context, const BACNET_ADDRESS *destination,
    const uint8_t *npdu, uint16_t npdu_length)
{
    capture_t *capture = (capture_t *)context;
    assert(capture != NULL);
    assert(destination != NULL);
    assert(npdu != NULL);
    assert(npdu_length <= sizeof(capture->npdu));
    if (capture->sends == 0u && npdu_length <= sizeof(capture->first_npdu)) {
        capture->first_destination = *destination;
        memcpy(capture->first_npdu, npdu, npdu_length);
        capture->first_npdu_length = npdu_length;
    }
    capture->sends++;
    capture->destination = *destination;
    memcpy(capture->npdu, npdu, npdu_length);
    capture->npdu_length = npdu_length;
    return 1;
}

static int capture_delivery(
    void *context, const BACNET_ADDRESS *source,
    const uint8_t *npdu, uint16_t npdu_length)
{
    delivery_capture_t *capture = (delivery_capture_t *)context;
    assert(capture != NULL);
    assert(source != NULL);
    assert(npdu != NULL);
    assert(npdu_length >= 2u);
    capture->deliveries++;
    capture->source = *source;
    return 1;
}

static uint16_t make_npdu(
    uint8_t *buffer, uint16_t capacity,
    uint16_t destination_network, uint8_t destination_mac,
    uint8_t hop_count, const uint8_t *apdu, uint16_t apdu_length)
{
    BACNET_ADDRESS destination;
    BACNET_NPDU_DATA data;
    int header_length;
    memset(&destination, 0, sizeof(destination));
    if (destination_network != 0u) {
        destination.net = destination_network;
        destination.len = destination_mac == 0xffu ? 0u : 1u;
        if (destination.len != 0u)
            destination.adr[0] = destination_mac;
    }
    npdu_encode_npdu_data(&data, false, MESSAGE_PRIORITY_NORMAL);
    data.hop_count = hop_count;
    header_length = npdu_encode_pdu(
        NULL, destination_network == 0u ? NULL : &destination,
        NULL, &data);
    assert(header_length > 0);
    assert((uint32_t)header_length + apdu_length <= capacity);
    assert(npdu_encode_pdu(
        buffer, destination_network == 0u ? NULL : &destination,
        NULL, &data) == header_length);
    memcpy(buffer + header_length, apdu, apdu_length);
    return (uint16_t)(header_length + apdu_length);
}

static void test_direct_network_forwarding_preserves_snet_sadr(void)
{
    avic_bacnet_network_layer layer;
    capture_t egress;
    BACNET_ADDRESS ingress_source;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u, 0x20u, 0x30u };
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA decoded_data;
    int offset;

    memset(&egress, 0, sizeof(egress));
    memset(&ingress_source, 0, sizeof(ingress_source));
    ingress_source.mac_len = 1u;
    ingress_source.mac[0] = 5u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, NULL) == AVIC_BACNET_NETWORK_OK);
    layer.ports[0].context = &egress;
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    uint16_t length = make_npdu(packet, sizeof(packet), 200u, 9u, 1u,
        apdu, sizeof(apdu));

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, packet, length)
        == AVIC_BACNET_NETWORK_OK);
    assert(egress.sends == 1u);
    assert(egress.destination.mac_len == 1u);
    assert(egress.destination.mac[0] == 9u);
    offset = bacnet_npdu_decode(egress.npdu, egress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 2);
    assert(decoded_destination.net == 0u);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 5u);
    /* The egress NPDU is addressed to the directly connected link, so
     * DNET/DADR and the routed hop-count field are no longer present. */
    assert((uint16_t)(egress.npdu_length - (uint16_t)offset) == sizeof(apdu));
    assert(memcmp(egress.npdu + offset, apdu, sizeof(apdu)) == 0);
}

static void test_direct_network_packet_is_not_reflected_to_ingress(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS source;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u };
    memset(&capture, 0, sizeof(capture));
    memset(&source, 0, sizeof(source));
    source.mac_len = 1u;
    source.mac[0] = 5u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    uint16_t length = make_npdu(packet, sizeof(packet),
        100u, 9u, 4u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, packet, length)
        == AVIC_BACNET_NETWORK_NO_ROUTE);
    assert(capture.sends == 0u);
}

static void test_global_broadcast_fans_out_and_decrements_hop_count(void)
{
    avic_bacnet_network_layer layer;
    capture_t first, second;
    delivery_capture_t delivered;
    BACNET_ADDRESS ingress_source;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA decoded_data;
    int offset;

    memset(&first, 0, sizeof(first));
    memset(&second, 0, sizeof(second));
    memset(&delivered, 0, sizeof(delivered));
    memset(&ingress_source, 0, sizeof(ingress_source));
    ingress_source.mac_len = 1u;
    ingress_source.mac[0] = 7u;
    avic_bacnet_network_layer_init(&layer, capture_delivery, &delivered);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &first) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &first) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 300u, capture_send, &second) == AVIC_BACNET_NETWORK_OK);
    uint16_t length = make_npdu(packet, sizeof(packet),
        BACNET_BROADCAST_NETWORK, 0xffu, 3u, apdu, sizeof(apdu));

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, packet, length)
        == AVIC_BACNET_NETWORK_OK);
    assert(delivered.deliveries == 1u);
    assert(first.sends == 1u);
    assert(second.sends == 1u);
    offset = bacnet_npdu_decode(first.npdu, first.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == BACNET_BROADCAST_NETWORK);
    assert(decoded_data.hop_count == 2u);
    assert(decoded_source.net == 100u);
}


static void test_global_broadcast_hop_one_is_not_forwarded(void)
{
    avic_bacnet_network_layer layer;
    capture_t egress;
    delivery_capture_t delivered;
    BACNET_ADDRESS ingress_source;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u };
    memset(&egress, 0, sizeof(egress));
    memset(&delivered, 0, sizeof(delivered));
    memset(&ingress_source, 0, sizeof(ingress_source));
    ingress_source.mac_len = 1u;
    ingress_source.mac[0] = 7u;
    avic_bacnet_network_layer_init(&layer, capture_delivery, &delivered);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    uint16_t length = make_npdu(packet, sizeof(packet),
        BACNET_BROADCAST_NETWORK, 0xffu, 1u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, packet, length)
        == AVIC_BACNET_NETWORK_OK);
    assert(delivered.deliveries == 1u);
    assert(egress.sends == 0u);

    length = make_npdu(packet, sizeof(packet),
        BACNET_BROADCAST_NETWORK, 0xffu, 0u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, packet, length)
        == AVIC_BACNET_NETWORK_OK);
    assert(delivered.deliveries == 2u);
    assert(egress.sends == 0u);
}



static void test_local_apdu_is_delivered_with_ingress_network(void)
{
    avic_bacnet_network_layer layer;
    delivery_capture_t delivered;
    BACNET_ADDRESS ingress_source;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u };
    memset(&delivered, 0, sizeof(delivered));
    memset(&ingress_source, 0, sizeof(ingress_source));
    ingress_source.mac_len = 1u;
    ingress_source.mac[0] = 11u;
    avic_bacnet_network_layer_init(&layer, capture_delivery, &delivered);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, NULL) == AVIC_BACNET_NETWORK_OK);
    uint16_t length = make_npdu(packet, sizeof(packet), 0u, 0u, 255u,
        apdu, sizeof(apdu));

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, packet, length)
        == AVIC_BACNET_NETWORK_OK);
    assert(delivered.deliveries == 1u);
    assert(delivered.source.net == 100u);
    assert(delivered.source.mac_len == 1u &&
        delivered.source.mac[0] == 11u);
}

static void test_failed_router_discovery_send_does_not_rate_limit_retry(void)
{
    avic_bacnet_network_layer layer;
    send_failure_capture_t ip, mstp;
    BACNET_ADDRESS destination;
    BACNET_NPDU_DATA data;
    const uint8_t apdu[] = { 0x10u, 0x20u };

    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&destination, 0, sizeof(destination));
    memset(&data, 0, sizeof(data));
    ip.fail = 1;
    mstp.fail = 1;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send_with_failure, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send_with_failure, &mstp) == AVIC_BACNET_NETWORK_OK);
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 9u;
    avic_bacnet_network_layer_set_time(&layer, 5000u);

    /* The application NPDU is accepted into the bounded queue, but no
     * discovery request was transmitted by either unavailable link. */
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 1u);
    assert(layer.discovery_count == 0u);
    assert(ip.attempts == 1u && mstp.attempts == 1u);
    assert(ip.sends == 0u && mstp.sends == 0u);

    /* Once a link recovers, the next application send must trigger discovery
     * immediately rather than being suppressed by a false rate-limit entry. */
    ip.fail = 0;
    mstp.fail = 0;
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 2u);
    assert(layer.discovery_count == 1u);
    assert(ip.attempts == 2u && mstp.attempts == 2u);
    assert(ip.sends == 1u && mstp.sends == 1u);
}

static void test_unknown_remote_network_requests_router_with_rate_limit(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip, mstp;
    BACNET_ADDRESS destination, router_source;
    BACNET_NPDU_DATA data, network_data, decoded_data;
    BACNET_ADDRESS decoded_destination, decoded_source;
    uint8_t apdu[] = { 0x10u, 0x20u };
    uint8_t advertisement[16];
    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&destination, 0, sizeof(destination));
    memset(&router_source, 0, sizeof(router_source));
    memset(&data, 0, sizeof(data));
    router_source.mac_len = 1u;
    router_source.mac[0] = 0x0bu;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp) == AVIC_BACNET_NETWORK_OK);
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 9u;
    avic_bacnet_network_layer_set_time(&layer, 5000u);

    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu))  > 0);
    assert(ip.sends == 1u && mstp.sends == 1u);
    assert(layer.pending_count == 1u);
    memset(&decoded_destination, 0, sizeof(decoded_destination));
    memset(&decoded_source, 0, sizeof(decoded_source));
    memset(&decoded_data, 0, sizeof(decoded_data));
    int offset = bacnet_npdu_decode(ip.npdu, ip.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(ip.npdu[offset] == 0x01u && ip.npdu[offset + 1u] == 0x2cu);

    /* More application traffic is retained without flooding discovery. */
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu))  > 0);
    assert(ip.sends == 1u && mstp.sends == 1u);
    avic_bacnet_network_layer_set_time(&layer, 6000u);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu))  > 0);
    assert(ip.sends == 1u && mstp.sends == 1u);
    assert(layer.pending_count == 3u);

    /* I-Am-Router learns the DNET and immediately replays all queued NPDUs. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    int header_length = npdu_encode_pdu(
        advertisement, NULL, NULL, &network_data);
    assert(header_length > 0);
    advertisement[header_length] = 0x01u;
    advertisement[header_length + 1u] = 0x2cu;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router_source, advertisement,
        (uint16_t)(header_length + 2)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 1u);
    assert(layer.discovery_count == 0u);
    assert(layer.pending_count == 0u);
    /* The three queued application NPDUs are replayed on the learned
     * IP route. Niagara also propagates the I-Am-Router announcement to
     * peer networks, so the MS/TP port observes the router advertisement. */
    assert(ip.sends == 4u && mstp.sends == 2u);
    assert(ip.destination.mac_len == 1u &&
        ip.destination.mac[0] == router_source.mac[0]);
    offset = bacnet_npdu_decode(mstp.npdu, mstp.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK);
    assert(mstp.npdu[offset] == 0x01u &&
        mstp.npdu[offset + 1u] == 0x2cu);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 5u && mstp.sends == 2u);
}

static void test_router_available_learns_unknown_route_and_flushes_pending(void)
{
    avic_bacnet_network_layer layer;
    capture_t port;
    BACNET_ADDRESS destination, router_source;
    BACNET_NPDU_DATA send_data, network_data;
    uint8_t packet[16];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length;

    memset(&port, 0, sizeof(port));
    memset(&destination, 0, sizeof(destination));
    memset(&router_source, 0, sizeof(router_source));
    memset(&send_data, 0, sizeof(send_data));
    router_source.mac_len = 1u;
    router_source.mac[0] = 0x0bu;
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 0x22u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &port) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);

    /* Unknown DNET is queued while Who-Is-Router discovery is issued. */
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.route_count == 0u);
    assert(layer.pending_count == 1u);
    assert(layer.discovery_count == 1u);
    assert(port.sends == 1u);

    /* Niagara creates the route from an unsolicited Router-Available DNET. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_AVAILABLE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x2cu;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router_source, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);

    assert(layer.route_count == 1u);
    assert(layer.routes[0].destination_network == 300u);
    assert(layer.routes[0].egress_network == 100u);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
    assert(layer.discovery_count == 0u);
    assert(layer.pending_count == 0u);
    assert(port.sends == 2u); /* discovery + queued application NPDU */
    assert(port.destination.mac_len == 1u);
    assert(port.destination.mac[0] == router_source.mac[0]);
}

static void test_router_busy_station_send_uses_avic_local_route_policy(void)
{
    avic_bacnet_network_layer layer;
    capture_t port;
    BACNET_ADDRESS destination, router_source;
    BACNET_NPDU_DATA send_data, network_data;
    uint8_t packet[16];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length;

    memset(&port, 0, sizeof(port));
    memset(&destination, 0, sizeof(destination));
    memset(&router_source, 0, sizeof(router_source));
    memset(&send_data, 0, sizeof(send_data));
    router_source.mac_len = 1u;
    router_source.mac[0] = 0x0bu;
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 0x22u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &port) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 1u && port.sends == 1u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x2cu;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router_source, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);

    assert(layer.route_count == 1u);
    assert(layer.routes[0].destination_network == 300u);
    assert(layer.routes[0].learned == 1u);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_BUSY);
    assert(layer.routes[0].busy_until_ms == 31000u);
    assert(layer.discovery_count == 0u);
    assert(layer.pending_count == 1u);
    assert(port.sends == 1u);

    /* AVIC keeps its local Station-command policy separate from transit
     * forwarding: a learned next hop remains usable for a local send while
     * Router-Busy is advertised. This is an explicit AVIC policy choice, not
     * a claim of byte-for-byte Niagara behavior. The first unknown-route
     * request remains queued until Router-Available. */
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 1u);
    assert(port.sends == 2u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_AVAILABLE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x2cu;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router_source, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);

    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
    assert(layer.pending_count == 0u);
    assert(port.sends == 3u); /* discovery + local send + first queued request */
    assert(port.destination.mac_len == 1u);
    assert(port.destination.mac[0] == router_source.mac[0]);
}

static void test_pending_npdu_retries_router_discovery_then_expires(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip, mstp;
    BACNET_ADDRESS destination;
    BACNET_NPDU_DATA data;
    const uint8_t apdu[] = { 0x10u, 0x20u };
    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&destination, 0, sizeof(destination));
    memset(&data, 0, sizeof(data));
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp) == AVIC_BACNET_NETWORK_OK);
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 7u;
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 1u && mstp.sends == 1u);
    assert(layer.pending_count == 1u);

    for (uint64_t now_ms = 6000u; now_ms <= 31000u; now_ms += 5000u) {
        avic_bacnet_network_layer_set_time(&layer, now_ms);
        (void)avic_bacnet_network_layer_purge_expired(
            &layer, now_ms, 24u * 60u * 60u * 1000u);
        assert(layer.pending_count == 1u);
        assert(layer.pending[0].retry_count ==
            (uint8_t)((now_ms - 1000u) / 5000u));
    }
    assert(ip.sends == 7u && mstp.sends == 7u);

    avic_bacnet_network_layer_set_time(&layer, 36000u);
    (void)avic_bacnet_network_layer_purge_expired(
        &layer, 36000u, 24u * 60u * 60u * 1000u);
    assert(layer.pending_count == 0u);
    assert(ip.sends == 7u && mstp.sends == 7u);
}

static void test_transit_unknown_dnet_requests_router_discovery(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress, egress;
    BACNET_ADDRESS source, decoded_destination, decoded_source;
    BACNET_NPDU_DATA decoded_data;
    uint8_t packet[64];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    memset(&ingress, 0, sizeof(ingress));
    memset(&egress, 0, sizeof(egress));
    memset(&source, 0, sizeof(source));
    source.mac_len = 1u;
    source.mac[0] = 0x04u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 9000u);
    uint16_t length = make_npdu(
        packet, sizeof(packet), 300u, 0x09u, 8u, apdu, sizeof(apdu));

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, packet, length) ==
        AVIC_BACNET_NETWORK_OK);
    assert(layer.pending_count == 1u);
    assert(ingress.sends == 0u && egress.sends == 1u);
    memset(&decoded_destination, 0, sizeof(decoded_destination));
    memset(&decoded_source, 0, sizeof(decoded_source));
    memset(&decoded_data, 0, sizeof(decoded_data));
    /* Router discovery is broadcast on the other enabled ports, not
     * reflected to the ingress network. Decode the egress capture. */
    int offset = bacnet_npdu_decode(
        egress.npdu, egress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(egress.npdu[offset] == 0x01u &&
        egress.npdu[offset + 1u] == 0x2cu);

    /* A repeated transit packet is throttled by the same per-DNET lookup. */
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, packet, length) ==
        AVIC_BACNET_NETWORK_OK);
    assert(layer.pending_count == 2u);
    assert(ingress.sends == 0u && egress.sends == 1u);

    uint16_t one_hop_length = make_npdu(
        packet, sizeof(packet), 300u, 0x09u, 1u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, packet, one_hop_length) ==
        AVIC_BACNET_NETWORK_HOP_LIMIT);
    assert(layer.pending_count == 2u);
}

static void test_router_busy_available_reject_and_busy_timeout(void)
{
    avic_bacnet_network_layer layer;
    capture_t port;
    BACNET_ADDRESS router, destination;
    BACNET_NPDU_DATA network_data, send_data;
    uint8_t packet[16];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length;

    memset(&port, 0, sizeof(port));
    memset(&router, 0, sizeof(router));
    memset(&destination, 0, sizeof(destination));
    memset(&send_data, 0, sizeof(send_data));
    router.mac_len = 1u;
    router.mac[0] = 0x08u;
    destination.net = 400u;
    destination.len = 1u;
    destination.adr[0] = 0x22u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &port) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].learned == 0u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_BUSY);
    assert(layer.routes[0].busy_until_ms == 31000u);

    /* Explicitly configured Station next hops remain usable while the
     * remote router advertises Busy; Busy rejects transit forwarding. */
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 0u);
    assert(port.sends == 1u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_AVAILABLE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
    assert(layer.pending_count == 0u);
    assert(port.sends == 1u);

    /* A new Busy indication expires after Niagara's 30-second timer. */
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].busy_until_ms == 31000u);
    avic_bacnet_network_layer_set_time(&layer, 30000u);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 0u);
    assert(port.sends == 2u);
    (void)avic_bacnet_network_layer_purge_expired(
        &layer, 31000u, 24u * 60u * 60u * 1000u);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
    assert(layer.pending_count == 0u);
    assert(port.sends == 2u);

    /* Reject-No-Route makes the learned next hop unavailable until re-learn. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    packet[header_length] = NETWORK_REJECT_NO_ROUTE;
    packet[header_length + 1u] = 0x01u;
    packet[header_length + 2u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 3)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_UNAVAILABLE);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 1u);

    /* A monotonic clock near UINT64_MAX must not wrap Router-Busy into an
     * already-expired deadline. */
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, UINT64_MAX - 100u);
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_BUSY);
    assert(layer.routes[0].busy_until_ms == UINT64_MAX);
}

static void test_router_status_list_validation_is_atomic(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS router;
    BACNET_NPDU_DATA network_data;
    uint8_t packet[16];
    int header_length;

    memset(&capture, 0, sizeof(capture));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 0x08u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 500u, 100u, &router) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u; /* valid DNET 400 */
    packet[header_length + 2u] = 0xffu;
    packet[header_length + 3u] = 0xffu; /* invalid global-broadcast DNET */
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 4u)) ==
        AVIC_BACNET_NETWORK_MALFORMED_NPDU);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
    assert(layer.routes[1].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
}

static void test_router_available_list_capacity_failure_is_atomic(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS router;
    BACNET_NPDU_DATA network_data;
    uint8_t packet[16];
    int header_length;

    memset(&capture, 0, sizeof(capture));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 0x08u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    for (uint16_t i = 0u; i < AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES - 1u; ++i) {
        assert(avic_bacnet_network_layer_add_route(
            &layer, (uint16_t)(1000u + i), 100u, &router)
            == AVIC_BACNET_NETWORK_OK);
    }
    assert(layer.route_count ==
        AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES - 1u);

    /* Establish a Busy status on an existing route. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x03u;
    packet[header_length + 1u] = 0xe8u; /* DNET 1000 */
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_BUSY);

    /* The first DNET would be recovered and the second learned, but the
     * third exceeds capacity. The entire multi-DNET message must roll back. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_AVAILABLE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x03u;
    packet[header_length + 1u] = 0xe8u; /* Existing DNET 1000 */
    packet[header_length + 2u] = 0x13u;
    packet[header_length + 3u] = 0x88u; /* DNET 5000 fills final slot */
    packet[header_length + 4u] = 0x13u;
    packet[header_length + 5u] = 0x89u; /* DNET 5001 exceeds capacity */

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 6u)) == AVIC_BACNET_NETWORK_CAPACITY);

    assert(layer.route_count ==
        AVIC_BACNET_NETWORK_LAYER_MAX_ROUTES - 1u);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_BUSY);
    for (size_t i = 0u; i < layer.route_count; ++i) {
        assert(layer.routes[i].destination_network != 5000u);
        assert(layer.routes[i].destination_network != 5001u);
    }
}

static void test_router_busy_available_propagates_to_peer_ports(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress, peer;
    BACNET_ADDRESS router, decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[16];
    int header_length, offset;

    memset(&ingress, 0, sizeof(ingress));
    memset(&peer, 0, sizeof(peer));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 0x08u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &peer) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, UINT64_MAX - 100u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_BUSY);
    assert(layer.routes[0].busy_until_ms == UINT64_MAX);
    assert(peer.sends == 1u);
    offset = bacnet_npdu_decode(peer.npdu, peer.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK);
    assert(peer.npdu[offset] == 0x01u &&
        peer.npdu[offset + 1u] == 0x90u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_AVAILABLE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(peer.sends == 2u);
    offset = bacnet_npdu_decode(peer.npdu, peer.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_ROUTER_AVAILABLE_TO_NETWORK);
}

static void test_i_could_be_router_marks_not_connected_until_i_am(void)
{
    avic_bacnet_network_layer layer;
    capture_t port;
    BACNET_ADDRESS router, destination;
    BACNET_NPDU_DATA network_data, send_data;
    uint8_t packet[16];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length;

    memset(&port, 0, sizeof(port));
    memset(&router, 0, sizeof(router));
    memset(&destination, 0, sizeof(destination));
    memset(&send_data, 0, sizeof(send_data));
    router.mac_len = 1u;
    router.mac[0] = 0x08u;
    destination.net = 400u;
    destination.len = 1u;
    destination.adr[0] = 0x22u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &port) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_COULD_BE_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 1u);
    assert(layer.routes[0].router_status ==
        AVIC_BACNET_ROUTER_NOT_CONNECTED);

    /* Niagara sendRequest uses the learned next hop even before I-Am-Router
     * changes the candidate status to OK. This is Station-originated traffic,
     * not transit forwarding through receiveRemoteTraffic. */
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 0u);
    assert(port.sends == 2u);
    assert(port.first_destination.mac_len == router.mac_len);
    assert(port.first_destination.mac[0] == router.mac[0]);
    {
        BACNET_ADDRESS first_destination, first_source;
        BACNET_NPDU_DATA first_data;
        int first_offset = bacnet_npdu_decode(port.first_npdu,
            port.first_npdu_length, &first_destination, &first_source,
            &first_data);
        assert(first_offset > 0);
        assert(first_data.network_layer_message != 0u);
        assert(first_data.network_message_type ==
            NETWORK_MESSAGE_ESTABLISH_CONNECTION_TO_NETWORK);
        assert(port.first_npdu[first_offset] == 0x01u);
        assert(port.first_npdu[first_offset + 1u] == 0x90u);
        assert(port.first_npdu[first_offset + 2u] == 120u);
    }

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
    assert(layer.pending_count == 0u);
    assert(port.sends == 2u);
}

static void test_i_could_be_router_rejects_malformed_networks_atomically(void)
{
    avic_bacnet_network_layer layer;
    capture_t port;
    BACNET_ADDRESS router;
    BACNET_NPDU_DATA network_data;
    uint8_t packet[16];
    int header_length;

    memset(&port, 0, sizeof(port));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 0x08u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &port) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_COULD_BE_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);

    /* The message must carry exactly one valid DNET and must never create
     * a route from a truncated or reserved network number. */
    packet[header_length] = 0x01u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 1u))
        == AVIC_BACNET_NETWORK_MALFORMED_NPDU);
    assert(layer.route_count == 0u);

    packet[header_length] = 0x00u;
    packet[header_length + 1u] = 0x00u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u))
        == AVIC_BACNET_NETWORK_MALFORMED_NPDU);
    assert(layer.route_count == 0u);

    packet[header_length] = 0xffu;
    packet[header_length + 1u] = 0xffu;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet,
        (uint16_t)(header_length + 2u))
        == AVIC_BACNET_NETWORK_MALFORMED_NPDU);
    assert(layer.route_count == 0u);
}

static void test_establish_and_disconnect_connection_are_rejected(void)
{
    avic_bacnet_network_layer layer;
    capture_t port;
    BACNET_ADDRESS source, decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[16];
    int header_length, offset;

    memset(&port, 0, sizeof(port));
    memset(&source, 0, sizeof(source));
    source.mac_len = 1u;
    source.mac[0] = 0x07u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &port) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ESTABLISH_CONNECTION_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    packet[header_length + 2u] = 120u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, packet,
        (uint16_t)(header_length + 3u)) == AVIC_BACNET_NETWORK_OK);
    assert(port.sends == 1u);
    assert(port.destination.mac_len == 1u);
    assert(port.destination.mac[0] == source.mac[0]);
    offset = bacnet_npdu_decode(port.npdu, port.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK);
    assert(port.npdu[offset] == NETWORK_REJECT_UNKNOWN_ERROR);
    assert(port.npdu[offset + 1u] == 0x01u &&
        port.npdu[offset + 2u] == 0x90u);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_DISCONNECT_CONNECTION_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(port.sends == 2u);
    offset = bacnet_npdu_decode(port.npdu, port.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK);
    assert(port.npdu[offset] == NETWORK_REJECT_UNKNOWN_ERROR);
    assert(port.npdu[offset + 1u] == 0x01u &&
        port.npdu[offset + 2u] == 0x90u);
}

static void test_busy_transit_route_returns_reject_to_original_source(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress, egress;
    BACNET_ADDRESS router, device_source, decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[64];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length, offset;

    memset(&ingress, 0, sizeof(ingress));
    memset(&egress, 0, sizeof(egress));
    memset(&router, 0, sizeof(router));
    memset(&device_source, 0, sizeof(device_source));
    router.mac_len = 1u;
    router.mac[0] = 0x08u;
    device_source.mac_len = 1u;
    device_source.mac[0] = 0x05u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 200u, &router) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_ROUTER_BUSY_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 200u, &router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_BUSY);
    assert(ingress.sends == 1u); /* Busy announcement propagated */

    uint16_t npdu_length = make_npdu(
        packet, sizeof(packet), 400u, 0x22u, 8u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &device_source, packet, npdu_length) ==
        AVIC_BACNET_NETWORK_OK);
    assert(ingress.sends == 2u);
    assert(ingress.destination.mac_len == 1u);
    assert(ingress.destination.mac[0] == device_source.mac[0]);
    offset = bacnet_npdu_decode(ingress.npdu, ingress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK);
    assert(ingress.npdu[offset] == NETWORK_REJECT_ROUTER_BUSY);
    assert(ingress.npdu[offset + 1u] == 0x01u &&
        ingress.npdu[offset + 2u] == 0x90u);

    /* A Reject-No-Route from the selected router is returned upstream. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = NETWORK_REJECT_NO_ROUTE;
    packet[header_length + 1u] = 0x01u;
    packet[header_length + 2u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 200u, &router, packet,
        (uint16_t)(header_length + 3u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_UNAVAILABLE);
    npdu_length = make_npdu(
        packet, sizeof(packet), 400u, 0x22u, 8u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &device_source, packet, npdu_length) ==
        AVIC_BACNET_NETWORK_OK);
    assert(ingress.sends == 3u);
    offset = bacnet_npdu_decode(ingress.npdu, ingress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_REJECT_MESSAGE_TO_NETWORK);
    assert(ingress.npdu[offset] == NETWORK_REJECT_NO_ROUTE);
}

static void test_unknown_who_is_router_is_forwarded_with_original_snet(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress, peer;
    BACNET_ADDRESS requester, decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[16];
    int header_length, offset;

    memset(&ingress, 0, sizeof(ingress));
    memset(&peer, 0, sizeof(peer));
    memset(&requester, 0, sizeof(requester));
    requester.mac_len = 1u;
    requester.mac[0] = 0x05u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &peer) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x2cu; /* unknown DNET 300 */
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &requester, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(ingress.sends == 0u);
    assert(peer.sends == 1u);
    offset = bacnet_npdu_decode(peer.npdu, peer.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == requester.mac[0]);
    assert(peer.npdu[offset] == 0x01u &&
        peer.npdu[offset + 1u] == 0x2cu);
}

static void test_forwarded_i_am_learns_via_original_local_snet(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress, source_network;
    BACNET_ADDRESS immediate_router, original_router;
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[24];
    int header_length, offset;

    memset(&ingress, 0, sizeof(ingress));
    memset(&source_network, 0, sizeof(source_network));
    memset(&immediate_router, 0, sizeof(immediate_router));
    memset(&original_router, 0, sizeof(original_router));
    immediate_router.mac_len = 1u;
    immediate_router.mac[0] = 0x08u;
    original_router.net = 100u;
    original_router.len = 1u;
    original_router.adr[0] = 0x0bu;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &source_network) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(
        packet, NULL, &original_router, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 200u, &immediate_router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);

    assert(layer.route_count == 1u);
    assert(layer.routes[0].destination_network == 400u);
    assert(layer.routes[0].egress_network == 100u);
    assert(layer.routes[0].next_hop.mac_len == 1u);
    assert(layer.routes[0].next_hop.mac[0] == original_router.adr[0]);

    /* The forwarded I-Am is relayed to peers with the original SNET/SADR. */
    assert(source_network.sends == 1u);
    offset = bacnet_npdu_decode(source_network.npdu,
        source_network.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u &&
        decoded_source.adr[0] == original_router.adr[0]);
}

static void test_forwarded_who_is_reply_uses_original_snet_port(void)
{
    avic_bacnet_network_layer layer;
    capture_t source_network, ingress;
    BACNET_ADDRESS immediate_router, route_next_hop, request_source;
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[24];
    int header_length, offset;

    memset(&source_network, 0, sizeof(source_network));
    memset(&ingress, 0, sizeof(ingress));
    memset(&immediate_router, 0, sizeof(immediate_router));
    memset(&route_next_hop, 0, sizeof(route_next_hop));
    memset(&request_source, 0, sizeof(request_source));
    immediate_router.mac_len = 1u;
    immediate_router.mac[0] = 0x08u;
    route_next_hop.mac_len = 1u;
    route_next_hop.mac[0] = 0x06u;
    request_source.net = 100u;
    request_source.len = 1u;
    request_source.adr[0] = 0x05u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &source_network) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 100u, &route_next_hop) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(
        packet, NULL, &request_source, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 200u, &immediate_router, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);

    assert(source_network.sends == 1u);
    assert(ingress.sends == 0u);
    offset = bacnet_npdu_decode(source_network.npdu,
        source_network.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK);
    assert(source_network.npdu[offset] == 0x01u &&
        source_network.npdu[offset + 1u] == 0x90u);
}

static void test_unqualified_who_is_advertises_only_routes_off_ingress(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress, peer;
    BACNET_ADDRESS requester, route_egress;
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[16];
    int header_length, offset;

    memset(&ingress, 0, sizeof(ingress));
    memset(&peer, 0, sizeof(peer));
    memset(&requester, 0, sizeof(requester));
    memset(&route_egress, 0, sizeof(route_egress));
    requester.mac_len = 1u;
    requester.mac[0] = 0x05u;
    route_egress.mac_len = 1u;
    route_egress.mac[0] = 0x06u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &peer) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 200u, &route_egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 500u, 100u, &requester) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &requester, packet,
        (uint16_t)header_length) == AVIC_BACNET_NETWORK_OK);
    assert(ingress.sends == 1u);
    assert(peer.sends == 0u);
    offset = bacnet_npdu_decode(ingress.npdu, ingress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK);
    assert(ingress.npdu[offset] == 0x01u &&
        ingress.npdu[offset + 1u] == 0x90u);
    assert(ingress.npdu_length == (uint16_t)(offset + 2));
}

static void test_transit_pending_npdu_replays_with_hop_decrement(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress, egress;
    BACNET_ADDRESS device_source, router_source;
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[64];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length, offset;

    memset(&ingress, 0, sizeof(ingress));
    memset(&egress, 0, sizeof(egress));
    memset(&device_source, 0, sizeof(device_source));
    memset(&router_source, 0, sizeof(router_source));
    device_source.mac_len = 1u;
    device_source.mac[0] = 0x04u;
    router_source.mac_len = 1u;
    router_source.mac[0] = 0x08u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);

    uint16_t npdu_length = make_npdu(
        packet, sizeof(packet), 300u, 0x09u, 8u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &device_source, packet, npdu_length) ==
        AVIC_BACNET_NETWORK_OK);
    assert(layer.pending_count == 1u);
    assert(ingress.sends == 0u && egress.sends == 1u); /* Who-Is excludes source */

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(packet, NULL, NULL, &network_data);
    assert(header_length > 0);
    packet[header_length] = 0x01u;
    packet[header_length + 1u] = 0x2cu;
    assert(avic_bacnet_network_layer_receive(
        &layer, 200u, &router_source, packet,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);

    assert(layer.pending_count == 0u);
    assert(ingress.sends == 1u); /* forwarded I-Am-Router */
    assert(egress.sends == 2u);
    assert(egress.destination.mac_len == 1u);
    assert(egress.destination.mac[0] == router_source.mac[0]);
    offset = bacnet_npdu_decode(egress.npdu, egress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 300u);
    assert(decoded_destination.len == 1u &&
        decoded_destination.adr[0] == 0x09u);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u &&
        decoded_source.adr[0] == device_source.mac[0]);
    assert(decoded_data.hop_count == 7u);
    assert(egress.npdu_length - (uint16_t)offset == sizeof(apdu));
    assert(memcmp(egress.npdu + offset, apdu, sizeof(apdu)) == 0);
}

static void test_station_source_identity_and_broadcast_scope(void)
{
    avic_bacnet_network_layer layer;
    capture_t local_port, remote_port;
    BACNET_ADDRESS station_source, next_hop;
    BACNET_ADDRESS local_broadcast, global_broadcast, remote_destination;
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int offset;

    memset(&local_port, 0, sizeof(local_port));
    memset(&remote_port, 0, sizeof(remote_port));
    memset(&station_source, 0, sizeof(station_source));
    memset(&next_hop, 0, sizeof(next_hop));
    memset(&local_broadcast, 0, sizeof(local_broadcast));
    memset(&global_broadcast, 0, sizeof(global_broadcast));
    memset(&remote_destination, 0, sizeof(remote_destination));
    memset(&data, 0, sizeof(data));
    station_source.net = 100u;
    station_source.len = 1u;
    station_source.adr[0] = 0x11u;
    station_source.mac_len = 1u;
    station_source.mac[0] = 0x11u;
    next_hop.mac_len = 1u;
    next_hop.mac[0] = 0x08u;
    global_broadcast.net = BACNET_BROADCAST_NETWORK;
    remote_destination.net = 400u;
    remote_destination.len = 1u;
    remote_destination.adr[0] = 0x22u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &local_port) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &remote_port) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &station_source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 200u, &next_hop) == AVIC_BACNET_NETWORK_OK);

    /* Local broadcast stays on the Station source network. */
    assert(avic_bacnet_network_layer_send(
        &layer, &local_broadcast, &data, apdu, sizeof(apdu)) > 0);
    assert(local_port.sends == 1u && remote_port.sends == 0u);
    offset = bacnet_npdu_decode(local_port.npdu, local_port.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 0u);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 0x11u);

    /* Global broadcast retains DNET 65535 and fans out to every port. */
    assert(avic_bacnet_network_layer_send(
        &layer, &global_broadcast, &data, apdu, sizeof(apdu)) > 0);
    assert(local_port.sends == 2u && remote_port.sends == 1u);
    offset = bacnet_npdu_decode(remote_port.npdu, remote_port.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == BACNET_BROADCAST_NETWORK);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 0x11u);

    /* Routed Station traffic carries the same SNET/SADR identity. */
    assert(avic_bacnet_network_layer_send(
        &layer, &remote_destination, &data, apdu, sizeof(apdu)) > 0);
    assert(remote_port.sends == 2u);
    offset = bacnet_npdu_decode(remote_port.npdu, remote_port.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 400u);
    assert(decoded_destination.len == 1u &&
        decoded_destination.adr[0] == 0x22u);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 0x11u);
}

static void test_mstp_slave_station_mac_is_valid_source_identity(void)
{
    avic_bacnet_network_layer layer;
    capture_t mstp_port;
    BACNET_ADDRESS station_source, broadcast, decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u };
    memset(&mstp_port, 0, sizeof(mstp_port));
    memset(&station_source, 0, sizeof(station_source));
    memset(&broadcast, 0, sizeof(broadcast));
    memset(&data, 0, sizeof(data));
    station_source.net = 200u;
    station_source.len = 1u;
    station_source.adr[0] = 200u; /* valid MS/TP slave station MAC */
    station_source.mac_len = 1u;
    station_source.mac[0] = 200u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp_port) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &station_source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send(
        &layer, &broadcast, &data, apdu, sizeof(apdu)) > 0);
    assert(mstp_port.sends == 1u);
    int offset = bacnet_npdu_decode(mstp_port.npdu, mstp_port.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_source.net == 200u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 200u);
}

static void test_station_router_discovery_excludes_source_port(void)
{
    avic_bacnet_network_layer layer;
    capture_t source_port, peer_port;
    BACNET_ADDRESS source, destination, decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u };
    int offset;

    memset(&source_port, 0, sizeof(source_port));
    memset(&peer_port, 0, sizeof(peer_port));
    memset(&source, 0, sizeof(source));
    memset(&destination, 0, sizeof(destination));
    memset(&data, 0, sizeof(data));
    source.net = 100u;
    source.len = 1u;
    source.adr[0] = 0x11u;
    source.mac_len = 1u;
    source.mac[0] = 0x11u;
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 0x22u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &source_port) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &peer_port) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &source) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);

    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 1u);
    assert(source_port.sends == 0u);
    assert(peer_port.sends == 1u);
    offset = bacnet_npdu_decode(peer_port.npdu, peer_port.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(peer_port.npdu[offset] == 0x01u &&
        peer_port.npdu[offset + 1u] == 0x2cu);

    /* A second source network gets its own discovery fan-out, even inside
     * the first source network's rate-limit window. */
    source.net = 200u;
    source.adr[0] = 0x12u;
    source.mac[0] = 0x12u;
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 2u);
    assert(layer.discovery_count == 2u);
    assert(source_port.sends == 1u);
    assert(peer_port.sends == 1u);
}

static void test_explicit_local_broadcast_all_ports_for_management(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip, mstp;
    BACNET_NPDU_DATA data, decoded_data;
    BACNET_ADDRESS decoded_destination, decoded_source, station_source;
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int offset;

    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&station_source, 0, sizeof(station_source));
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp) == AVIC_BACNET_NETWORK_OK);
    station_source.net = 100u;
    station_source.len = 1u;
    station_source.mac_len = 1u;
    station_source.adr[0] = 7u;
    station_source.mac[0] = 7u;
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &station_source) == AVIC_BACNET_NETWORK_OK);
    npdu_encode_npdu_data(&data, false, MESSAGE_PRIORITY_NORMAL);
    assert(avic_bacnet_network_layer_send_local_broadcast_all_ports(
        &layer, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 1u && mstp.sends == 1u);
    offset = bacnet_npdu_decode(mstp.npdu, mstp.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 0u);
    assert(decoded_source.net == 0u);
    assert(decoded_source.len == 0u);
    assert(decoded_data.network_layer_message == 0u);
    assert(mstp.npdu_length - (uint16_t)offset == sizeof(apdu));
    assert(memcmp(mstp.npdu + offset, apdu, sizeof(apdu)) == 0);
    offset = bacnet_npdu_decode(ip.npdu, ip.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_source.net == 0u);
    assert(decoded_source.len == 0u);
}

static void run_route_recovery_for_all_pending_ingress(unsigned mode)
{
    avic_bacnet_network_layer layer;
    capture_t ingress_a, ingress_b, egress;
    BACNET_ADDRESS router;
    memset(&ingress_a, 0, sizeof(ingress_a));
    memset(&ingress_b, 0, sizeof(ingress_b));
    memset(&egress, 0, sizeof(egress));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 7u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress_a) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &ingress_b) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 300u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 300u, &router) == AVIC_BACNET_NETWORK_OK);

    /* Two accepted NPDUs for the same DNET arrived through different local
     * BACnet ports. Each ingress needs its own Who-Is-Router exclusion. */
    layer.pending[0].destination_network = 400u;
    layer.pending[0].npdu_length = 1u;
    layer.pending[0].npdu[0] = 0x01u;
    layer.pending[0].queued_at_ms = 1000u;
    layer.pending[0].source_network = 100u;
    layer.pending[0].used = 1u;
    layer.pending[1].destination_network = 400u;
    layer.pending[1].npdu_length = 1u;
    layer.pending[1].npdu[0] = 0x01u;
    layer.pending[1].queued_at_ms = 1000u;
    layer.pending[1].source_network = 200u;
    layer.pending[1].used = 1u;
    layer.pending_count = 2u;

    if (mode == 0u) {
        assert(avic_bacnet_network_layer_remove_route(
            &layer, 400u) == AVIC_BACNET_NETWORK_OK);
    } else if (mode == 1u) {
        assert(avic_bacnet_network_layer_set_port_enabled(
            &layer, 300u, 0u) == AVIC_BACNET_NETWORK_OK);
    } else {
        assert(mode == 2u);
        assert(avic_bacnet_network_layer_purge_expired(
            &layer, 2000u, 1000u) == 1u);
    }

    assert(layer.route_count == 0u);
    assert(layer.pending_count == 2u);
    assert(layer.discovery_count == 2u);
    assert(ingress_a.sends == 1u); /* query excluding ingress B */
    assert(ingress_b.sends == 1u); /* query excluding ingress A */
    assert(egress.sends == (mode == 1u ? 0u : 2u));

    unsigned saw_exclude_a = 0u, saw_exclude_b = 0u;
    for (size_t i = 0u; i < layer.discovery_count; ++i) {
        if (layer.discoveries[i].destination_network == 400u &&
            layer.discoveries[i].exclude_network == 100u)
            saw_exclude_a = 1u;
        if (layer.discoveries[i].destination_network == 400u &&
            layer.discoveries[i].exclude_network == 200u)
            saw_exclude_b = 1u;
    }
    assert(saw_exclude_a != 0u && saw_exclude_b != 0u);
}

static void test_route_recovery_discovers_for_each_pending_ingress(void)
{
    run_route_recovery_for_all_pending_ingress(0u); /* explicit withdrawal */
    run_route_recovery_for_all_pending_ingress(1u); /* egress stopped */
    run_route_recovery_for_all_pending_ingress(2u); /* route aged out */
}

static void test_router_route_lifetime_refresh_and_expiry(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS router, other_router;
    memset(&capture, 0, sizeof(capture));
    memset(&router, 0, sizeof(router));
    memset(&other_router, 0, sizeof(other_router));
    router.mac_len = 1u;
    router.mac[0] = 7u;
    other_router.mac_len = 1u;
    other_router.mac[0] = 8u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);

    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 300u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].last_update_ms == 1000u);

    /* A fresh router advertisement refreshes the existing DNET entry. */
    avic_bacnet_network_layer_set_time(&layer, 5000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 300u, 100u, &other_router) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 1u);
    assert(layer.routes[0].last_update_ms == 5000u);
    assert(layer.routes[0].next_hop.mac[0] == 8u);

    /* Niagara-style age-out uses monotonic time and does not expire early. */
    assert(avic_bacnet_network_layer_purge_expired(
        &layer, 14999u, 10000u) == 0u);
    assert(layer.route_count == 1u);
    assert(avic_bacnet_network_layer_purge_expired(
        &layer, 15000u, 10000u) == 1u);
    assert(layer.route_count == 0u);

    /* A backwards clock observation cannot accidentally age a route. */
    avic_bacnet_network_layer_set_time(&layer, 20000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 301u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_purge_expired(
        &layer, 19999u, 1000u) == 0u);
    assert(layer.route_count == 1u);

    /* If an aged route was Busy, keep its queued NPDU and restart discovery. */
    avic_bacnet_network_layer_set_time(&layer, 30000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 302u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    layer.routes[0].last_update_ms = 39000u; /* Keep DNET 301 alive. */
    layer.routes[1].router_status = AVIC_BACNET_ROUTER_BUSY;
    layer.routes[1].busy_until_ms = 60000u;
    layer.pending[0].destination_network = 302u;
    layer.pending[0].npdu_length = 1u;
    layer.pending[0].npdu[0] = 0x01u;
    layer.pending[0].queued_at_ms = 40000u;
    layer.pending[0].used = 1u;
    layer.pending_count = 1u;
    assert(avic_bacnet_network_layer_purge_expired(
        &layer, 40000u, 10000u) == 1u);
    assert(layer.pending_count == 1u);
    assert(layer.discovery_count == 1u);
    assert(capture.sends == 1u);
    BACNET_NPDU_DATA decoded;
    BACNET_ADDRESS decoded_destination, decoded_source;
    memset(&decoded, 0, sizeof(decoded));
    memset(&decoded_destination, 0, sizeof(decoded_destination));
    memset(&decoded_source, 0, sizeof(decoded_source));
    int decoded_length = bacnet_npdu_decode(capture.npdu,
        capture.npdu_length, &decoded_destination, &decoded_source,
        &decoded);
    assert(decoded_length > 0);
    assert(decoded.network_layer_message != 0u);
    assert(decoded.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(capture.npdu[decoded_length] == 0x01u &&
        capture.npdu[decoded_length + 1] == 0x2eu); /* DNET 302 */
}

static void test_explicit_route_withdrawal_restarts_pending_discovery(void)
{
    avic_bacnet_network_layer layer;
    capture_t first, second;
    BACNET_ADDRESS router, destination, decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u, 0x20u };

    memset(&first, 0, sizeof(first));
    memset(&second, 0, sizeof(second));
    memset(&router, 0, sizeof(router));
    memset(&destination, 0, sizeof(destination));
    memset(&data, 0, sizeof(data));
    router.mac_len = 1u;
    router.mac[0] = 7u;
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 9u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &first) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &second) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 300u, 200u, &router) == AVIC_BACNET_NETWORK_OK);

    layer.routes[0].router_status = AVIC_BACNET_ROUTER_BUSY;
    layer.routes[0].busy_until_ms = 31000u;
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 0u);
    assert(first.sends == 0u && second.sends == 1u);

    assert(avic_bacnet_network_layer_remove_route(
        &layer, 300u) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 0u);
    /* The next Station request has no route and starts discovery on both
     * links while remaining in the bounded pending queue. */
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 1u);
    assert(layer.discovery_count == 1u);
    assert(first.sends == 1u && second.sends == 2u);

    int offset = bacnet_npdu_decode(first.npdu, first.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(first.npdu[offset] == 0x01u &&
        first.npdu[offset + 1u] == 0x2cu);
}

static void test_stopped_egress_restarts_pending_route_discovery(void)
{
    avic_bacnet_network_layer layer;
    capture_t surviving, stopped;
    BACNET_ADDRESS router, destination, decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u, 0x20u };

    memset(&surviving, 0, sizeof(surviving));
    memset(&stopped, 0, sizeof(stopped));
    memset(&router, 0, sizeof(router));
    memset(&destination, 0, sizeof(destination));
    memset(&data, 0, sizeof(data));
    router.mac_len = 1u;
    router.mac[0] = 7u;
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 9u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &surviving) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &stopped) == AVIC_BACNET_NETWORK_OK);
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 300u, 200u, &router) == AVIC_BACNET_NETWORK_OK);

    /* An unavailable route queues application traffic and starts one
     * discovery on both live links. Stopping its egress must not strand it. */
    layer.routes[0].router_status = AVIC_BACNET_ROUTER_UNAVAILABLE;
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 1u);
    assert(surviving.sends == 1u && stopped.sends == 1u);

    assert(avic_bacnet_network_layer_set_port_enabled(
        &layer, 200u, 0u) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 0u);
    assert(layer.pending_count == 1u);
    assert(layer.discovery_count == 1u);
    assert(surviving.sends == 2u);
    assert(stopped.sends == 1u);

    int offset = bacnet_npdu_decode(surviving.npdu, surviving.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message != 0u);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(surviving.npdu[offset] == 0x01u &&
        surviving.npdu[offset + 1u] == 0x2cu);
}

static void test_disabled_local_network_cannot_be_shadowed_by_route(void)
{
    avic_bacnet_network_layer layer;
    capture_t egress;
    BACNET_ADDRESS next_hop;
    memset(&egress, 0, sizeof(egress));
    memset(&next_hop, 0, sizeof(next_hop));
    next_hop.mac_len = 1u;
    next_hop.mac[0] = 9u;

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_port_enabled(
        &layer, 200u, 0u) == AVIC_BACNET_NETWORK_OK);

    assert(avic_bacnet_network_layer_add_route(
        &layer, 200u, 100u, &next_hop)
        == AVIC_BACNET_NETWORK_DUPLICATE_NETWORK);
    assert(layer.route_count == 0u);

    BACNET_ADDRESS destination;
    BACNET_NPDU_DATA data;
    const uint8_t apdu[] = { 0x10u };
    memset(&destination, 0, sizeof(destination));
    memset(&data, 0, sizeof(data));
    destination.net = 200u;
    destination.mac_len = 1u;
    destination.mac[0] = 0x07u;
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) == 0);
    assert(layer.pending_count == 0u);
    assert(egress.sends == 0u);

    assert(avic_bacnet_network_layer_set_port_enabled(
        &layer, 200u, 1u) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 200u, 100u, &next_hop)
        == AVIC_BACNET_NETWORK_DUPLICATE_NETWORK);
    assert(layer.route_count == 0u);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(egress.sends == 1u);
}

static void test_global_broadcast_routes_without_local_apdu_consumer(void)
{
    avic_bacnet_network_layer layer;
    capture_t egress;
    BACNET_ADDRESS ingress_source;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u, 0x20u };

    memset(&egress, 0, sizeof(egress));
    memset(&ingress_source, 0, sizeof(ingress_source));
    ingress_source.mac_len = 1u;
    ingress_source.mac[0] = 7u;
    /* A router-only Network Layer may have no local APDU consumer. */
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    uint16_t length = make_npdu(packet, sizeof(packet),
        BACNET_BROADCAST_NETWORK, 0xffu, 2u, apdu, sizeof(apdu));

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, packet, length)
        == AVIC_BACNET_NETWORK_OK);
    assert(egress.sends == 1u);
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA decoded_data;
    int offset = bacnet_npdu_decode(egress.npdu, egress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == BACNET_BROADCAST_NETWORK);
    assert(decoded_data.hop_count == 1u);
    assert(decoded_source.net == 100u);
}

static void test_hop_limit_and_duplicate_network_are_rejected(void)
{
    avic_bacnet_network_layer layer;
    capture_t egress;
    BACNET_ADDRESS ingress_source, next_hop;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u };
    memset(&egress, 0, sizeof(egress));
    memset(&ingress_source, 0, sizeof(ingress_source));
    memset(&next_hop, 0, sizeof(next_hop));
    ingress_source.mac_len = 1u;
    ingress_source.mac[0] = 1u;
    next_hop.mac_len = 1u;
    next_hop.mac[0] = 6u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 0u, capture_send, &egress) == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &egress)
        == AVIC_BACNET_NETWORK_DUPLICATE_NETWORK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 200u, &next_hop) == AVIC_BACNET_NETWORK_OK);
    uint16_t length = make_npdu(packet, sizeof(packet), 400u, 2u, 0u,
        apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, packet, length)
        == AVIC_BACNET_NETWORK_HOP_LIMIT);
    assert(egress.sends == 0u);
}


static void test_i_am_router_learns_route_and_forwards_via_next_hop(void)
{
    avic_bacnet_network_layer layer;
    capture_t egress;
    delivery_capture_t delivered;
    BACNET_ADDRESS router_source, ingress_source;
    uint8_t advertisement[16], request[32];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    BACNET_NPDU_DATA network_data, decoded_data;
    BACNET_ADDRESS decoded_destination, decoded_source;
    int header_length, offset;

    memset(&egress, 0, sizeof(egress));
    memset(&delivered, 0, sizeof(delivered));
    memset(&router_source, 0, sizeof(router_source));
    memset(&ingress_source, 0, sizeof(ingress_source));
    router_source.mac_len = 1u;
    router_source.mac[0] = 6u;
    ingress_source.mac_len = 1u;
    ingress_source.mac[0] = 5u;
    avic_bacnet_network_layer_init(&layer, capture_delivery, &delivered);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(advertisement, NULL, NULL, &network_data)
        == header_length);
    advertisement[header_length] = 0x01u;
    advertisement[header_length + 1] = 0x90u; /* network 400 */
    assert(avic_bacnet_network_layer_receive(
        &layer, 200u, &router_source, advertisement,
        (uint16_t)(header_length + 2)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 1u);
    assert(layer.routes[0].destination_network == 400u);
    /* Niagara forwards I-Am-Router to peer ports with the original SNET/SADR. */
    assert(egress.sends == 1u);
    offset = bacnet_npdu_decode(egress.npdu, egress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK);
    assert(decoded_source.net == 200u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 6u);

    uint16_t request_length = make_npdu(request, sizeof(request),
        400u, 12u, 5u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, request, request_length)
        == AVIC_BACNET_NETWORK_OK);
    assert(egress.sends == 2u);
    assert(egress.destination.mac_len == 1u);
    assert(egress.destination.mac[0] == 6u);
    offset = bacnet_npdu_decode(egress.npdu, egress.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 400u);
    assert(decoded_destination.len == 1u &&
        decoded_destination.adr[0] == 12u);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 5u);
    assert(decoded_data.hop_count == 4u);
    uint16_t one_hop_length = make_npdu(request, sizeof(request),
        400u, 12u, 1u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, request, one_hop_length)
        == AVIC_BACNET_NETWORK_HOP_LIMIT);
    assert(egress.sends == 2u);

    uint16_t exhausted_length = make_npdu(request, sizeof(request),
        400u, 12u, 0u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &ingress_source, request, exhausted_length)
        == AVIC_BACNET_NETWORK_HOP_LIMIT);
    /* A hop-limit drop must not emit a third frame on either port. */
    assert(egress.sends == 2u);
    assert(avic_bacnet_network_layer_set_port_enabled(
        &layer, 200u, 0u) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 0u);
}


static void test_who_is_router_replies_with_known_network(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress_capture, egress_capture;
    BACNET_ADDRESS requester, next_hop;
    BACNET_NPDU_DATA network_data, decoded_data;
    BACNET_ADDRESS decoded_destination, decoded_source;
    uint8_t who_is[16];
    int header_length, offset;

    memset(&ingress_capture, 0, sizeof(ingress_capture));
    memset(&egress_capture, 0, sizeof(egress_capture));
    memset(&requester, 0, sizeof(requester));
    memset(&next_hop, 0, sizeof(next_hop));
    requester.mac_len = 1u;
    requester.mac[0] = 5u;
    next_hop.mac_len = 1u;
    next_hop.mac[0] = 6u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress_capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &egress_capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 200u, &next_hop) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK, true,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(who_is, NULL, NULL, &network_data)
        == header_length);
    who_is[header_length] = 0x01u;
    who_is[header_length + 1] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &requester, who_is,
        (uint16_t)(header_length + 2)) == AVIC_BACNET_NETWORK_OK);
    assert(ingress_capture.sends == 1u);
    assert(ingress_capture.destination.mac_len == 0u);
    offset = bacnet_npdu_decode(ingress_capture.npdu,
        ingress_capture.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK);
    assert(ingress_capture.npdu[offset] == 0x01u);
    assert(ingress_capture.npdu[offset + 1] == 0x90u);
    assert(egress_capture.sends == 0u);

    /* A router does not claim the network on which the request arrived. */
    who_is[header_length] = 0u;
    who_is[header_length + 1u] = 100u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &requester, who_is,
        (uint16_t)(header_length + 2)) == AVIC_BACNET_NETWORK_OK);
    assert(ingress_capture.sends == 1u);
}


static void test_initialize_routing_table_learns_routes_and_acks(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress_capture;
    BACNET_ADDRESS router;
    BACNET_NPDU_DATA network_data, decoded_data, send_data;
    BACNET_ADDRESS decoded_destination, decoded_source, pending_destination;
    uint8_t initialize[24];
    const uint8_t pending_apdu[] = { 0x10u, 0x20u };
    int header_length, offset;

    memset(&ingress_capture, 0, sizeof(ingress_capture));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 8u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress_capture) == AVIC_BACNET_NETWORK_OK);

    memset(&pending_destination, 0, sizeof(pending_destination));
    memset(&send_data, 0, sizeof(send_data));
    pending_destination.net = 400u;
    pending_destination.len = 1u;
    pending_destination.adr[0] = 0x22u;
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_send(
        &layer, &pending_destination, &send_data,
        pending_apdu, sizeof(pending_apdu)) > 0);
    assert(layer.pending_count == 1u);
    assert(ingress_capture.sends == 1u); /* Who-Is-Router */

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(initialize, NULL, NULL, &network_data);
    assert(header_length > 0);
    initialize[header_length] = 1u; /* one route */
    initialize[header_length + 1u] = 0x01u;
    initialize[header_length + 2u] = 0x90u; /* DNET 400 */
    initialize[header_length + 3u] = 3u; /* upstream port id */
    initialize[header_length + 4u] = 1u; /* one info octet */
    initialize[header_length + 5u] = 0x55u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, initialize,
        (uint16_t)(header_length + 6u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 1u);
    assert(layer.routes[0].destination_network == 400u);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_UNKNOWN);
    assert(layer.pending_count == 1u); /* IRT does not confirm router status */
    assert(ingress_capture.sends == 2u); /* discovery + ACK */
    assert(ingress_capture.destination.mac_len == 1u);
    assert(ingress_capture.destination.mac[0] == router.mac[0]);
    offset = bacnet_npdu_decode(ingress_capture.npdu,
        ingress_capture.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_layer_message);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_INIT_RT_TABLE_ACK);
    assert(ingress_capture.npdu[offset] == 0u);

    /* I-Am-Router confirms the path and releases the queued application NPDU. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(initialize, NULL, NULL, &network_data);
    assert(header_length > 0);
    initialize[header_length] = 0x01u;
    initialize[header_length + 1u] = 0x90u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, initialize,
        (uint16_t)(header_length + 2u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
    assert(layer.pending_count == 0u);
    assert(ingress_capture.sends == 3u);

    /* A subsequent empty IRT request returns the learned portInfo bytes. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(initialize, NULL, NULL, &network_data);
    assert(header_length > 0);
    initialize[header_length] = 0u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, initialize,
        (uint16_t)(header_length + 1u)) == AVIC_BACNET_NETWORK_OK);
    assert(ingress_capture.sends == 4u);
    offset = bacnet_npdu_decode(ingress_capture.npdu,
        ingress_capture.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_INIT_RT_TABLE_ACK);
    assert(ingress_capture.npdu[offset] == 2u);
    /* Direct network 100 is first; DNET 400 retains one 0x55 portInfo byte. */
    assert(ingress_capture.npdu[offset + 1u] == 0u &&
        ingress_capture.npdu[offset + 2u] == 100u);
    assert(ingress_capture.npdu[offset + 4u] == 0u);
    assert(ingress_capture.npdu[offset + 5u] == 0x01u &&
        ingress_capture.npdu[offset + 6u] == 0x90u);
    assert(ingress_capture.npdu[offset + 8u] == 1u);
    assert(ingress_capture.npdu[offset + 9u] == 0x55u);

    /* Truncated Initialize-Routing-Table entries are rejected atomically. */
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(initialize, NULL, NULL, &network_data);
    assert(header_length > 0);
    initialize[header_length] = 1u;
    initialize[header_length + 1u] = 0x01u;
    initialize[header_length + 2u] = 0x91u; /* DNET 401 */
    initialize[header_length + 3u] = 3u;
    initialize[header_length + 4u] = 3u; /* claims more bytes than provided */
    initialize[header_length + 5u] = 0x55u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, initialize,
        (uint16_t)(header_length + 6u)) ==
        AVIC_BACNET_NETWORK_MALFORMED_NPDU);
    assert(layer.route_count == 1u);
    assert(layer.routes[0].destination_network == 400u);
    assert(layer.routes[0].router_status == AVIC_BACNET_ROUTER_AVAILABLE);
}

static void test_initialize_routing_table_port_zero_withdraws_route(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS router;
    BACNET_NPDU_DATA network_data, decoded_data;
    BACNET_ADDRESS decoded_destination, decoded_source;
    uint8_t packet[16];
    int header_length, offset;
    memset(&capture, 0, sizeof(capture));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 8u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 100u, &router) == AVIC_BACNET_NETWORK_OK);
    /* Model an application NPDU retained while the route is being updated. */
    layer.pending[0].destination_network = 400u;
    layer.pending[0].npdu_length = 2u;
    layer.pending[0].queued_at_ms = 1u;
    layer.pending[0].used = 1u;
    layer.pending[0].npdu[0] = 0x01u;
    layer.pending[0].npdu[1] = 0x20u;
    layer.pending_count = 1u;
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(packet, NULL, NULL, &network_data) == header_length);
    packet[header_length] = 1u;
    packet[header_length + 1u] = 0x01u;
    packet[header_length + 2u] = 0x90u;
    packet[header_length + 3u] = 0u; /* Niagara: portId zero withdraws DNET */
    packet[header_length + 4u] = 0u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet, (uint16_t)(header_length + 5u))
        == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 0u);
    /* ACK plus a fresh Who-Is-Router; the pending application NPDU survives. */
    assert(capture.sends == 2u);
    assert(layer.pending_count == 1u);
    assert(layer.discovery_count == 1u);
    offset = bacnet_npdu_decode(capture.npdu, capture.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_WHO_IS_ROUTER_TO_NETWORK);
    assert(capture.npdu[offset] == 0x01u);
    assert(capture.npdu[offset + 1] == 0x90u);
}

static void test_initialize_routing_table_empty_request_returns_local_table(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS requester, decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[16];
    int header_length, offset;
    memset(&capture, 0, sizeof(capture));
    memset(&requester, 0, sizeof(requester));
    requester.mac_len = 1u;
    requester.mac[0] = 9u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(packet, NULL, NULL, &network_data) == header_length);
    packet[header_length] = 0u; /* empty table requests our current table */
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &requester, packet, (uint16_t)(header_length + 1u))
        == AVIC_BACNET_NETWORK_OK);
    assert(capture.sends == 1u);
    offset = bacnet_npdu_decode(capture.npdu, capture.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type == NETWORK_MESSAGE_INIT_RT_TABLE_ACK);
    assert(capture.npdu[offset] == 2u);
    assert(capture.npdu[offset + 1u] == 0u);
    assert(capture.npdu[offset + 2u] == 100u);
    assert(capture.npdu[offset + 3u] == 1u);
    assert(capture.npdu[offset + 4u] == 0u);
    assert(capture.npdu[offset + 5u] == 0u);
    assert(capture.npdu[offset + 6u] == 200u);
    assert(capture.npdu[offset + 7u] == 2u);
    assert(capture.npdu[offset + 8u] == 0u);
}

static void test_initialize_routing_table_ack_does_not_learn_routes(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS router;
    BACNET_NPDU_DATA network_data;
    uint8_t packet[16];
    int header_length;
    memset(&capture, 0, sizeof(capture));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 8u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE_ACK, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(packet, NULL, NULL, &network_data) == header_length);
    packet[header_length] = 1u;
    packet[header_length + 1u] = 0x01u;
    packet[header_length + 2u] = 0x90u;
    packet[header_length + 3u] = 1u;
    packet[header_length + 4u] = 0u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, packet, (uint16_t)(header_length + 5u))
        == AVIC_BACNET_NETWORK_OK);
    assert(layer.route_count == 0u);
    assert(capture.sends == 0u);
}


static void test_network_layer_accepts_more_than_four_logical_ports(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS requester, decoded_destination, decoded_source;
    BACNET_NPDU_DATA network_data, decoded_data;
    uint8_t packet[16];
    int header_length, offset;
    memset(&capture, 0, sizeof(capture));
    memset(&requester, 0, sizeof(requester));
    requester.mac_len = 1u;
    requester.mac[0] = 9u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    for (uint16_t i = 0u; i < 45u; ++i) {
        assert(avic_bacnet_network_layer_add_port(
            &layer, (uint16_t)(i + 1u), capture_send, &capture)
            == AVIC_BACNET_NETWORK_OK);
    }
    assert(layer.port_count == 45u);
    assert(layer.ports[0].port_id == 1u);
    assert(layer.ports[44].port_id == 45u);
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(packet, NULL, NULL, &network_data) == header_length);
    packet[header_length] = 0u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 1u, &requester, packet, (uint16_t)(header_length + 1u))
        == AVIC_BACNET_NETWORK_OK);
    offset = bacnet_npdu_decode(capture.npdu, capture.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type == NETWORK_MESSAGE_INIT_RT_TABLE_ACK);
    assert(capture.npdu[offset] == 45u);
    assert(capture.npdu[offset + 3u] == 1u);
    assert(capture.npdu[offset + (44u * 4u) + 3u] == 45u);
}


static void test_port_start_advertises_other_networks_and_its_network_number(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS next_hop, decoded_destination, decoded_source;
    BACNET_NPDU_DATA decoded_data;
    int offset;
    memset(&capture, 0, sizeof(capture));
    memset(&next_hop, 0, sizeof(next_hop));
    next_hop.mac_len = 1u;
    next_hop.mac[0] = 7u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 200u, &next_hop) == AVIC_BACNET_NETWORK_OK);

    assert(avic_bacnet_network_layer_announce_port(&layer, 100u)
        == AVIC_BACNET_NETWORK_OK);
    assert(capture.sends == 2u);
    assert(capture.first_destination.mac_len == 0u);
    offset = bacnet_npdu_decode(capture.first_npdu,
        capture.first_npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_I_AM_ROUTER_TO_NETWORK);
    assert(capture.first_npdu[offset] == 0u);
    assert(capture.first_npdu[offset + 1u] == 200u);
    assert(capture.first_npdu[offset + 2u] == 1u);
    assert(capture.first_npdu[offset + 3u] == 144u);

    offset = bacnet_npdu_decode(capture.npdu,
        capture.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type ==
        NETWORK_MESSAGE_NETWORK_NUMBER_IS);
    assert(capture.destination.mac_len == 0u);
    assert(capture.npdu[offset] == 0u);
    assert(capture.npdu[offset + 1u] == 100u);
    assert(capture.npdu[offset + 2u] == NETWORK_NUMBER_CONFIGURED);
}

static void test_what_is_network_number_replies_on_ingress_port(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS requester, decoded_destination, decoded_source;
    BACNET_NPDU_DATA request_data, decoded_data;
    uint8_t request[16], response[16];
    int header_length, offset;
    memset(&capture, 0, sizeof(capture));
    memset(&requester, 0, sizeof(requester));
    requester.mac_len = 1u;
    requester.mac[0] = 9u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    npdu_encode_npdu_network(&request_data,
        NETWORK_MESSAGE_WHAT_IS_NETWORK_NUMBER, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &request_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(request, NULL, NULL, &request_data) == header_length);
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &requester, request, (uint16_t)header_length)
        == AVIC_BACNET_NETWORK_OK);
    assert(capture.sends == 1u);
    memcpy(response, capture.npdu, capture.npdu_length);
    offset = bacnet_npdu_decode(response, capture.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_data.network_message_type == NETWORK_MESSAGE_NETWORK_NUMBER_IS);
    assert(decoded_destination.net == 0u && decoded_destination.len == 0u);
    assert(capture.destination.mac_len == 0u);
    assert(response[offset] == 0u);
    assert(response[offset + 1u] == 100u);
    assert(response[offset + 2u] == NETWORK_NUMBER_CONFIGURED);
}

static void test_network_number_is_is_consumed_not_delivered_as_apdu(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS source;
    BACNET_NPDU_DATA data;
    uint8_t packet[16];
    int header_length;
    memset(&capture, 0, sizeof(capture));
    memset(&source, 0, sizeof(source));
    source.mac_len = 1u;
    source.mac[0] = 7u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    npdu_encode_npdu_network(&data,
        NETWORK_MESSAGE_NETWORK_NUMBER_IS, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(packet, NULL, NULL, &data) == header_length);
    packet[header_length] = 0u;
    packet[header_length + 1u] = 200u; /* mismatch is diagnostic in Niagara */
    packet[header_length + 2u] = NETWORK_NUMBER_CONFIGURED;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, packet, (uint16_t)(header_length + 3u))
        == AVIC_BACNET_NETWORK_OK);
    assert(capture.sends == 0u);
}


static void test_router_table_capacity_failure_is_atomic(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS router;
    BACNET_NPDU_DATA network_data;
    uint8_t initialize[8u + 1u + 129u * 4u];
    int header_length;

    memset(&capture, 0, sizeof(capture));
    memset(&router, 0, sizeof(router));
    router.mac_len = 1u;
    router.mac[0] = 8u;
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 999u, 100u, &router) == AVIC_BACNET_NETWORK_OK);

    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, NULL, &network_data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(initialize, NULL, NULL, &network_data)
        == header_length);
    initialize[header_length] = 129u;
    for (uint16_t i = 0u; i < 129u; ++i) {
        uint16_t offset = (uint16_t)(header_length + 1u + i * 4u);
        uint16_t dnet = (uint16_t)(500u + i);
        initialize[offset] = (uint8_t)(dnet >> 8);
        initialize[offset + 1u] = (uint8_t)dnet;
        initialize[offset + 2u] = 3u;
        initialize[offset + 3u] = 0u;
    }

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &router, initialize,
        (uint16_t)(header_length + 1u + 129u * 4u))
        == AVIC_BACNET_NETWORK_CAPACITY);
    assert(layer.route_count == 1u);
    assert(layer.routes[0].destination_network == 999u);
}


static void test_routed_local_delivery_keeps_previous_hop_mac(void)
{
    avic_bacnet_network_layer layer;
    delivery_capture_t delivered;
    BACNET_ADDRESS link_source, routed_source;
    BACNET_NPDU_DATA data;
    uint8_t packet[32];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length;

    memset(&delivered, 0, sizeof(delivered));
    memset(&link_source, 0, sizeof(link_source));
    memset(&routed_source, 0, sizeof(routed_source));
    link_source.mac_len = 1u;
    link_source.mac[0] = 5u; /* immediate router/link address */
    routed_source.net = 400u;
    routed_source.len = 1u;
    routed_source.adr[0] = 44u; /* original remote device address */
    npdu_encode_npdu_data(&data, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(NULL, NULL, &routed_source, &data);
    assert(header_length > 0);
    assert(npdu_encode_pdu(packet, NULL, &routed_source, &data)
        == header_length);
    memcpy(packet + header_length, apdu, sizeof(apdu));
    avic_bacnet_network_layer_init(&layer, capture_delivery, &delivered);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, NULL) == AVIC_BACNET_NETWORK_OK);

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &link_source, packet,
        (uint16_t)(header_length + sizeof(apdu)))
        == AVIC_BACNET_NETWORK_OK);
    assert(delivered.deliveries == 1u);
    assert(delivered.source.net == 400u);
    assert(delivered.source.len == 1u && delivered.source.adr[0] == 44u);
    assert(delivered.source.mac_len == 1u && delivered.source.mac[0] == 5u);
}

static void test_station_send_npdu_entry_preserves_stack_encoded_packet(void)
{
    avic_bacnet_network_layer layer;
    capture_t capture;
    BACNET_ADDRESS destination;
    BACNET_NPDU_DATA data;
    uint8_t npdu[64];
    const uint8_t apdu[] = { 0x30u, 0x05u, 0x0cu };
    int header_length;
    memset(&capture, 0, sizeof(capture));
    memset(&destination, 0, sizeof(destination));
    destination.net = 200u;
    npdu_encode_npdu_data(&data, true, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(npdu, NULL, NULL, &data);
    assert(header_length > 0);
    memcpy(npdu + header_length, apdu, sizeof(apdu));
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send_npdu(
        &layer, &destination, &data, npdu,
        (unsigned)header_length + sizeof(apdu)) > 0);
    assert(capture.sends == 1u);
    assert(capture.npdu_length == (uint16_t)(header_length + sizeof(apdu)));
    assert(memcmp(capture.npdu, npdu, capture.npdu_length) == 0);

    /* Network-layer messages are already encoded by h_npdu as well. */
    npdu_encode_npdu_network(
        &data, NETWORK_MESSAGE_WHAT_IS_NETWORK_NUMBER, false,
        MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(npdu, NULL, NULL, &data);
    assert(header_length > 0);
    capture.sends = 0u;
    assert(avic_bacnet_network_layer_send_npdu(
        &layer, &destination, &data, npdu, (unsigned)header_length) > 0);
    assert(capture.sends == 1u);
    assert(capture.npdu_length == (uint16_t)header_length);
    assert(memcmp(capture.npdu, npdu, capture.npdu_length) == 0);
}

static void test_station_send_selects_direct_network_port(void){
    avic_bacnet_network_layer layer;
    capture_t ip, mstp;
    BACNET_ADDRESS destination, decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u, 0x20u, 0x30u };
    int offset;
    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&destination, 0, sizeof(destination));
    destination.net = 200u;
    destination.mac_len = 1u;
    destination.mac[0] = 9u;
    npdu_encode_npdu_data(&data, true, MESSAGE_PRIORITY_NORMAL);
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 0u);
    assert(mstp.sends == 1u);
    assert(mstp.destination.mac_len == 1u && mstp.destination.mac[0] == 9u);
    offset = bacnet_npdu_decode(mstp.npdu, mstp.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 0u);
    assert(decoded_data.data_expecting_reply);
    assert((uint16_t)(mstp.npdu_length - (uint16_t)offset) == sizeof(apdu));
    assert(memcmp(mstp.npdu + offset, apdu, sizeof(apdu)) == 0);
}

static void test_station_send_routes_remote_network_via_learned_router(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip, mstp;
    BACNET_ADDRESS destination, next_hop, decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int offset;
    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&destination, 0, sizeof(destination));
    memset(&next_hop, 0, sizeof(next_hop));
    destination.net = 300u;
    destination.len = 1u;
    destination.adr[0] = 12u;
    next_hop.mac_len = 1u;
    next_hop.mac[0] = 7u;
    npdu_encode_npdu_data(&data, true, MESSAGE_PRIORITY_NORMAL);
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_route(
        &layer, 300u, 200u, &next_hop) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 0u);
    assert(mstp.sends == 1u);
    assert(mstp.destination.mac_len == 1u && mstp.destination.mac[0] == 7u);
    offset = bacnet_npdu_decode(mstp.npdu, mstp.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 300u);
    assert(decoded_destination.len == 1u && decoded_destination.adr[0] == 12u);
    assert((uint16_t)(mstp.npdu_length - (uint16_t)offset) == sizeof(apdu));
    assert(memcmp(mstp.npdu + offset, apdu, sizeof(apdu)) == 0);
}

static void test_station_network_broadcast_uses_only_target_port(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip, mstp;
    BACNET_ADDRESS destination;
    BACNET_NPDU_DATA data;
    const uint8_t apdu[] = { 0x10u };
    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&destination, 0, sizeof(destination));
    destination.net = 200u;
    npdu_encode_npdu_data(&data, true, MESSAGE_PRIORITY_NORMAL);
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 0u);
    assert(mstp.sends == 1u);
    assert(mstp.destination.mac_len == 0u);
}

static void test_station_broadcast_sends_on_every_enabled_port(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip, mstp;
    BACNET_ADDRESS broadcast;
    BACNET_NPDU_DATA data;
    const uint8_t apdu[] = { 0x10u };
    memset(&ip, 0, sizeof(ip));
    memset(&mstp, 0, sizeof(mstp));
    memset(&broadcast, 0, sizeof(broadcast));
    broadcast.net = BACNET_BROADCAST_NETWORK;
    npdu_encode_npdu_data(&data, true, MESSAGE_PRIORITY_NORMAL);
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send(
        &layer, &broadcast, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 1u);
    assert(mstp.sends == 1u);
    assert(ip.destination.mac_len == 0u);
    assert(mstp.destination.mac_len == 0u);
}

static void test_rejects_oversized_npdu_address_fields(void)
{
    avic_bacnet_network_layer layer;
    capture_t ingress;
    delivery_capture_t delivered;
    BACNET_ADDRESS source;
    /* SNET/SADR with a seven-byte address exceeds BACnet's link-address bound. */
    uint8_t oversized_source[] = {
        0x01u, 0x08u, 0x00u, 0x64u, 0x07u,
        0x01u, 0x02u, 0x03u, 0x04u, 0x05u, 0x06u, 0x07u,
        0x10u
    };
    /* DNET/DADR with a seven-byte address must be rejected as well. */
    uint8_t oversized_destination[] = {
        0x01u, 0x20u, 0x00u, 0xc8u, 0x07u,
        0x01u, 0x02u, 0x03u, 0x04u, 0x05u, 0x06u, 0x07u,
        0xffu, 0x10u
    };

    memset(&ingress, 0, sizeof(ingress));
    memset(&delivered, 0, sizeof(delivered));
    memset(&source, 0, sizeof(source));
    source.mac_len = 1u;
    source.mac[0] = 0x11u;
    avic_bacnet_network_layer_init(&layer, capture_delivery, &delivered);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ingress) == AVIC_BACNET_NETWORK_OK);

    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, oversized_source,
        (uint16_t)sizeof(oversized_source)) ==
        AVIC_BACNET_NETWORK_MALFORMED_NPDU);
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &source, oversized_destination,
        (uint16_t)sizeof(oversized_destination)) ==
        AVIC_BACNET_NETWORK_MALFORMED_NPDU);
    assert(delivered.deliveries == 0u);
    assert(ingress.sends == 0u);

    /* The ingress peer is a link-layer identity. Reject missing or
     * oversized link addresses before decoding or routing any NPDU. */
    BACNET_ADDRESS invalid_source = source;
    invalid_source.mac_len = 0u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &invalid_source, oversized_destination,
        (uint16_t)sizeof(oversized_destination)) ==
        AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    invalid_source = source;
    invalid_source.len = 7u;
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &invalid_source, oversized_destination,
        (uint16_t)sizeof(oversized_destination)) ==
        AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    invalid_source = source;
    invalid_source.mac_len = (uint8_t)(MAX_MAC_LEN + 1u);
    assert(avic_bacnet_network_layer_receive(
        &layer, 100u, &invalid_source, oversized_destination,
        (uint16_t)sizeof(oversized_destination)) ==
        AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    assert(delivered.deliveries == 0u);
    assert(ingress.sends == 0u);
}

static void test_faulted_mstp_port_isolated_from_ip_and_peer_mstp(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip, faulted_mstp, healthy_mstp;
    delivery_capture_t delivered;
    BACNET_ADDRESS broadcast, source;
    BACNET_NPDU_DATA data;
    uint8_t packet[16];
    const uint8_t apdu[] = { 0x10u, 0x20u };

    memset(&ip, 0, sizeof(ip));
    memset(&faulted_mstp, 0, sizeof(faulted_mstp));
    memset(&healthy_mstp, 0, sizeof(healthy_mstp));
    memset(&delivered, 0, sizeof(delivered));
    memset(&broadcast, 0, sizeof(broadcast));
    memset(&source, 0, sizeof(source));
    broadcast.net = BACNET_BROADCAST_NETWORK;
    source.mac_len = 1u;
    source.mac[0] = 7u;
    npdu_encode_npdu_data(&data, true, MESSAGE_PRIORITY_NORMAL);

    avic_bacnet_network_layer_init(&layer, capture_delivery, &delivered);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &faulted_mstp) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 300u, capture_send, &healthy_mstp) == AVIC_BACNET_NETWORK_OK);

    /* A failed serial link is withdrawn without stopping the BACnet Network. */
    assert(avic_bacnet_network_layer_set_port_enabled(
        &layer, 200u, 0u) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send(
        &layer, &broadcast, &data, apdu, sizeof(apdu)) > 0);
    assert(ip.sends == 1u);
    assert(faulted_mstp.sends == 0u);
    assert(healthy_mstp.sends == 1u);

    /* The disabled network rejects ingress; a peer MS/TP network still serves APDUs. */
    uint16_t length = make_npdu(
        packet, sizeof(packet), 0u, 0u, 255u, apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_receive(
        &layer, 200u, &source, packet, length) == AVIC_BACNET_NETWORK_NO_ROUTE);
    assert(delivered.deliveries == 0u);
    assert(avic_bacnet_network_layer_receive(
        &layer, 300u, &source, packet, length) == AVIC_BACNET_NETWORK_OK);
    assert(delivered.deliveries == 1u);
    assert(delivered.source.net == 300u);
}

static void test_reply_uses_ingress_port_station_identity(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip_capture, mstp_capture;
    BACNET_ADDRESS ip_source, mstp_source, destination;
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int offset;

    memset(&ip_capture, 0, sizeof(ip_capture));
    memset(&mstp_capture, 0, sizeof(mstp_capture));
    memset(&ip_source, 0, sizeof(ip_source));
    memset(&mstp_source, 0, sizeof(mstp_source));
    memset(&destination, 0, sizeof(destination));
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip_capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp_capture) == AVIC_BACNET_NETWORK_OK);

    ip_source.net = 100u;
    ip_source.len = 6u;
    ip_source.mac_len = 6u;
    memset(ip_source.adr, 0x11, 6u);
    memset(ip_source.mac, 0x11, 6u);
    mstp_source.net = 200u;
    mstp_source.len = 1u;
    mstp_source.mac_len = 1u;
    mstp_source.adr[0] = 42u;
    mstp_source.mac[0] = 42u;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 100u, &ip_source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 200u, &mstp_source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &ip_source) == AVIC_BACNET_NETWORK_OK);

    destination.net = 200u;
    destination.len = 1u;
    destination.mac_len = 1u;
    destination.adr[0] = 9u;
    destination.mac[0] = 9u;
    npdu_encode_npdu_data(&data, false, MESSAGE_PRIORITY_NORMAL);
    assert(avic_bacnet_network_layer_send_from_network(
        &layer, 200u, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(mstp_capture.sends == 1u);
    offset = bacnet_npdu_decode(mstp_capture.npdu,
        mstp_capture.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 0u);
    assert(decoded_source.net == 200u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 42u);

    destination.net = 100u;
    destination.len = 6u;
    destination.mac_len = 6u;
    memset(destination.adr, 0x22, 6u);
    memset(destination.mac, 0x22, 6u);
    assert(avic_bacnet_network_layer_send(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(ip_capture.sends == 1u);
    offset = bacnet_npdu_decode(ip_capture.npdu, ip_capture.npdu_length,
        &decoded_destination, &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_source.net == 100u);
    assert(decoded_source.len == 6u);
    assert(memcmp(decoded_source.adr, ip_source.adr, 6u) == 0);

    assert(avic_bacnet_network_layer_send_from_network(
        &layer, 300u, &destination, &data, apdu, sizeof(apdu)) == 0);

    /* A disabled ingress port must not originate a response or leave its
     * source identity installed for subsequent Station-originated traffic. */
    assert(avic_bacnet_network_layer_set_port_enabled(
        &layer, 200u, 0u) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_send_from_network(
        &layer, 200u, &destination, &data, apdu, sizeof(apdu)) == 0);
    assert(mstp_capture.sends == 1u);
    assert(layer.local_source_address_set != 0u);
    assert(layer.local_source_address.net == 100u);
    assert(memcmp(layer.local_source_address.adr, ip_source.adr, 6u) == 0);
}

static void test_async_send_uses_destination_egress_port_identity(void)
{
    avic_bacnet_network_layer layer;
    capture_t ip_capture, mstp_capture;
    BACNET_ADDRESS ip_source, mstp_source, destination, router;
    BACNET_ADDRESS decoded_destination, decoded_source;
    BACNET_NPDU_DATA data, decoded_data;
    const uint8_t apdu[] = { 0x10u, 0x20u };
    uint8_t encoded_npdu[32];
    int offset;

    memset(&ip_capture, 0, sizeof(ip_capture));
    memset(&mstp_capture, 0, sizeof(mstp_capture));
    memset(&ip_source, 0, sizeof(ip_source));
    memset(&mstp_source, 0, sizeof(mstp_source));
    memset(&destination, 0, sizeof(destination));
    memset(&router, 0, sizeof(router));
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &ip_capture) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &mstp_capture) == AVIC_BACNET_NETWORK_OK);

    ip_source.net = 100u;
    ip_source.len = 6u;
    ip_source.mac_len = 6u;
    memset(ip_source.adr, 0x11, 6u);
    memset(ip_source.mac, 0x11, 6u);
    mstp_source.net = 200u;
    mstp_source.len = 1u;
    mstp_source.mac_len = 1u;
    mstp_source.adr[0] = 42u;
    mstp_source.mac[0] = 42u;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 100u, &ip_source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 200u, &mstp_source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &ip_source) == AVIC_BACNET_NETWORK_OK);
    npdu_encode_npdu_data(&data, false, MESSAGE_PRIORITY_NORMAL);

    /* Asynchronous COV/client traffic to a directly attached MS/TP
     * destination must use that port's Station MAC, not the IP identity. */
    destination.net = 200u;
    destination.len = 1u;
    destination.adr[0] = 9u;
    assert(avic_bacnet_network_layer_send_to_destination(
        &layer, &destination, &data, apdu, sizeof(apdu)) > 0);
    assert(mstp_capture.sends == 1u);
    offset = bacnet_npdu_decode(mstp_capture.npdu,
        mstp_capture.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 0u);
    assert(decoded_source.net == 200u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 42u);

    /* A routed remote DNET uses the identity of the selected route egress. */
    router.mac_len = 1u;
    router.mac[0] = 7u;
    assert(avic_bacnet_network_layer_add_route(
        &layer, 400u, 200u, &router) == AVIC_BACNET_NETWORK_OK);
    destination.net = 400u;
    destination.len = 1u;
    destination.adr[0] = 40u;
    uint16_t encoded_length = make_npdu(
        encoded_npdu, sizeof(encoded_npdu), 400u, 40u, 255u,
        apdu, sizeof(apdu));
    assert(avic_bacnet_network_layer_send_npdu_to_destination(
        &layer, &destination, &data, encoded_npdu, encoded_length) > 0);
    assert(mstp_capture.sends == 2u);
    offset = bacnet_npdu_decode(mstp_capture.npdu,
        mstp_capture.npdu_length, &decoded_destination,
        &decoded_source, &decoded_data);
    assert(offset > 0);
    assert(decoded_destination.net == 400u);
    assert(decoded_source.net == 200u);
    assert(decoded_source.len == 1u && decoded_source.adr[0] == 42u);

    /* Temporary source selection must not leak into later Station traffic. */
    assert(layer.local_source_address_set != 0u);
    assert(layer.local_source_address.net == 100u);
    assert(layer.local_source_address.len == 6u);
    assert(memcmp(layer.local_source_address.adr, ip_source.adr, 6u) == 0);
}

static void test_local_source_address_requires_matching_link_identity(void)
{
    avic_bacnet_network_layer layer;
    BACNET_ADDRESS source;

    memset(&source, 0, sizeof(source));
    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, NULL) == AVIC_BACNET_NETWORK_OK);

    source.net = 100u;
    source.len = 1u;
    source.mac_len = 1u;
    source.adr[0] = 10u;
    source.mac[0] = 11u;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 100u, &source) == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &source) == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);

    source.mac[0] = source.adr[0];
    source.len = 2u;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 100u, &source) == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);

    source.len = 1u;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 100u, &source) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &source) == AVIC_BACNET_NETWORK_OK);

    /* A rejected reconfiguration must not partially replace the active
     * per-port or Station source identity. */
    source.mac[0] = 12u;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 100u, &source) == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &source) == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    assert(layer.ports[0].source_address_set != 0u);
    assert(layer.ports[0].source_address.adr[0] == 10u);
    assert(layer.ports[0].source_address.mac[0] == 10u);
    assert(layer.local_source_address_set != 0u);
    assert(layer.local_source_address.adr[0] == 10u);
    assert(layer.local_source_address.mac[0] == 10u);

    source.mac[0] = source.adr[0];
    source.net = BACNET_BROADCAST_NETWORK;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, BACNET_BROADCAST_NETWORK, &source)
        == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    source.net = 0u;
    assert(avic_bacnet_network_layer_set_source_address(
        &layer, &source) == AVIC_BACNET_NETWORK_INVALID_ARGUMENT);
    assert(layer.local_source_address.net == 100u);
}

static void test_initialize_routing_table_withdrawal_restarts_discovery_for_each_pending_ingress(void)
{
    avic_bacnet_network_layer layer;
    capture_t port100, port200, port300;
    BACNET_ADDRESS source100, source200, router, destination;
    BACNET_NPDU_DATA send_data, network_data;
    uint8_t initialize[16];
    const uint8_t apdu[] = { 0x10u, 0x20u };
    int header_length;

    memset(&port100, 0, sizeof(port100));
    memset(&port200, 0, sizeof(port200));
    memset(&port300, 0, sizeof(port300));
    memset(&source100, 0, sizeof(source100));
    memset(&source200, 0, sizeof(source200));
    memset(&router, 0, sizeof(router));
    memset(&destination, 0, sizeof(destination));
    memset(&send_data, 0, sizeof(send_data));

    avic_bacnet_network_layer_init(&layer, NULL, NULL);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 100u, capture_send, &port100) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 200u, capture_send, &port200) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_add_port(
        &layer, 300u, capture_send, &port300) == AVIC_BACNET_NETWORK_OK);

    source100.net = 100u;
    source100.len = 1u;
    source100.mac_len = 1u;
    source100.adr[0] = 10u;
    source100.mac[0] = 10u;
    source200.net = 200u;
    source200.len = 1u;
    source200.mac_len = 1u;
    source200.adr[0] = 20u;
    source200.mac[0] = 20u;
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 100u, &source100) == AVIC_BACNET_NETWORK_OK);
    assert(avic_bacnet_network_layer_set_port_source_address(
        &layer, 200u, &source200) == AVIC_BACNET_NETWORK_OK);

    destination.net = 400u;
    destination.len = 1u;
    destination.adr[0] = 40u;
    avic_bacnet_network_layer_set_time(&layer, 1000u);
    assert(avic_bacnet_network_layer_send_from_network(
        &layer, 100u, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(avic_bacnet_network_layer_send_from_network(
        &layer, 200u, &destination, &send_data, apdu, sizeof(apdu)) > 0);
    assert(layer.pending_count == 2u);
    assert(layer.discovery_count == 2u);

    /* A router withdraws DNET 400 through Initialize-Routing-Table.
     * Both pending source networks must restart discovery independently. */
    router.mac_len = 1u;
    router.mac[0] = 30u;
    npdu_encode_npdu_network(&network_data,
        NETWORK_MESSAGE_INIT_RT_TABLE, false, MESSAGE_PRIORITY_NORMAL);
    header_length = npdu_encode_pdu(initialize, NULL, NULL, &network_data);
    assert(header_length > 0);
    initialize[header_length] = 1u;
    initialize[header_length + 1u] = 0x01u;
    initialize[header_length + 2u] = 0x90u; /* DNET 400 */
    initialize[header_length + 3u] = 0u; /* portId 0 withdraws route */
    initialize[header_length + 4u] = 0u; /* no portInfo */

    assert(avic_bacnet_network_layer_receive(
        &layer, 300u, &router, initialize,
        (uint16_t)(header_length + 5u)) == AVIC_BACNET_NETWORK_OK);
    assert(layer.pending_count == 2u);
    assert(layer.discovery_count == 2u);
    assert(layer.discoveries[0].used != 0u);
    assert(layer.discoveries[1].used != 0u);
    assert(layer.discoveries[0].destination_network == 400u);
    assert(layer.discoveries[1].destination_network == 400u);
    assert(layer.discoveries[0].exclude_network !=
        layer.discoveries[1].exclude_network);
    assert(port100.sends == 2u);
    assert(port200.sends == 2u);
    /* Two fresh discovery broadcasts plus the IRT ACK to the router. */
    assert(port300.sends == 5u);
}

int main(void)
{
    test_failed_router_discovery_send_does_not_rate_limit_retry();
    test_faulted_mstp_port_isolated_from_ip_and_peer_mstp();
    test_reply_uses_ingress_port_station_identity();
    test_async_send_uses_destination_egress_port_identity();
    test_local_source_address_requires_matching_link_identity();
    test_rejects_oversized_npdu_address_fields();
    test_direct_network_forwarding_preserves_snet_sadr();
    test_direct_network_packet_is_not_reflected_to_ingress();
    test_global_broadcast_fans_out_and_decrements_hop_count();
    test_global_broadcast_hop_one_is_not_forwarded();
    test_local_apdu_is_delivered_with_ingress_network();
    test_hop_limit_and_duplicate_network_are_rejected();
    test_i_am_router_learns_route_and_forwards_via_next_hop();
    test_station_source_identity_and_broadcast_scope();
    test_mstp_slave_station_mac_is_valid_source_identity();
    test_explicit_local_broadcast_all_ports_for_management();
    test_station_router_discovery_excludes_source_port();
    test_forwarded_i_am_learns_via_original_local_snet();
    test_who_is_router_replies_with_known_network();
    test_unknown_who_is_router_is_forwarded_with_original_snet();
    test_forwarded_who_is_reply_uses_original_snet_port();
    test_unqualified_who_is_advertises_only_routes_off_ingress();
    test_initialize_routing_table_learns_routes_and_acks();
    test_initialize_routing_table_port_zero_withdraws_route();
    test_initialize_routing_table_withdrawal_restarts_discovery_for_each_pending_ingress();
    test_initialize_routing_table_empty_request_returns_local_table();
    test_initialize_routing_table_ack_does_not_learn_routes();
    test_router_table_capacity_failure_is_atomic();
    test_port_start_advertises_other_networks_and_its_network_number();
    test_what_is_network_number_replies_on_ingress_port();
    test_network_number_is_is_consumed_not_delivered_as_apdu();
    test_network_layer_accepts_more_than_four_logical_ports();
    test_routed_local_delivery_keeps_previous_hop_mac();
    test_station_send_npdu_entry_preserves_stack_encoded_packet();
    test_station_send_selects_direct_network_port();
    test_station_send_routes_remote_network_via_learned_router();
    test_station_network_broadcast_uses_only_target_port();
    test_station_broadcast_sends_on_every_enabled_port();
    test_unknown_remote_network_requests_router_with_rate_limit();
    test_router_available_learns_unknown_route_and_flushes_pending();
    test_router_busy_station_send_uses_avic_local_route_policy();
    test_router_busy_available_reject_and_busy_timeout();
    test_router_busy_available_propagates_to_peer_ports();
    test_i_could_be_router_marks_not_connected_until_i_am();
    test_establish_and_disconnect_connection_are_rejected();
    test_busy_transit_route_returns_reject_to_original_source();
    test_i_could_be_router_rejects_malformed_networks_atomically();
    test_router_status_list_validation_is_atomic();
    test_router_available_list_capacity_failure_is_atomic();
    test_pending_npdu_retries_router_discovery_then_expires();
    test_transit_unknown_dnet_requests_router_discovery();
    test_transit_pending_npdu_replays_with_hop_decrement();
    test_router_route_lifetime_refresh_and_expiry();
    test_route_recovery_discovers_for_each_pending_ingress();
    test_explicit_route_withdrawal_restarts_pending_discovery();
    test_stopped_egress_restarts_pending_route_discovery();
    test_disabled_local_network_cannot_be_shadowed_by_route();
    test_global_broadcast_routes_without_local_apdu_consumer();
    puts("BACnet shared Network Layer tests passed");
    return 0;
}
