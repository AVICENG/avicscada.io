#include "bacnet_network_link.h"

#include "bacnet/bacdcode.h"
#include "bacnet/datalink/bip.h"
#include "bacnet/datalink/bvlc.h"
#include "bacnet/npdu.h"

#include <string.h>

void avic_bacnet_network_link_init_ip(avic_bacnet_network_link *link)
{
    if (link == NULL) return;
    memset(link, 0, sizeof(*link));
    link->transport = AVIC_BACNET_LINK_IP;
}

void avic_bacnet_network_link_init_mstp(
    avic_bacnet_network_link *link,
    avic_mstp_dlmstp_port *session,
    uint64_t generation)
{
    if (link == NULL) return;
    memset(link, 0, sizeof(*link));
    link->transport = AVIC_BACNET_LINK_MSTP;
    link->mstp_session = session;
    link->generation = generation;
}

int avic_bacnet_network_link_send(
    void *context,
    const BACNET_ADDRESS *link_destination,
    const uint8_t *npdu,
    uint16_t npdu_length)
{
    avic_bacnet_network_link *link =
        (avic_bacnet_network_link *)context;
    if (link == NULL || link_destination == NULL || npdu == NULL ||
        npdu_length < 2u)
        return 0;

    if (link->transport == AVIC_BACNET_LINK_MSTP) {
        BACNET_ADDRESS destination = *link_destination;
        BACNET_NPDU_DATA npdu_data;
        if (link->mstp_session == NULL || link->generation == 0u ||
            bacnet_npdu_decode(npdu, npdu_length, NULL, NULL, &npdu_data) <= 0)
            return 0;
        return avic_mstp_dlmstp_port_send(
            link->mstp_session, link->generation, &destination,
            &npdu_data, (uint8_t *)npdu, npdu_length);
    }

    if (link->transport == AVIC_BACNET_LINK_IP) {
        BACNET_IP_ADDRESS destination;
        uint8_t bvlc[MAX_PDU + 4u];
        uint8_t message_type;
        int header_length;
        if (npdu_length > MAX_PDU ||
            (link_destination->mac_len != 0u &&
             link_destination->mac_len != BIP_ADDRESS_MAX))
            return 0;
        memset(&destination, 0, sizeof(destination));
        if (link_destination->mac_len == 0u) {
            if (!bip_get_broadcast_addr(&destination)) return 0;
            message_type = BVLC_ORIGINAL_BROADCAST_NPDU;
        } else {
            memcpy(destination.address, link_destination->mac,
                IP_ADDRESS_MAX);
            decode_unsigned16(&link_destination->mac[IP_ADDRESS_MAX],
                &destination.port);
            if (destination.port == 0u) return 0;
            message_type = BVLC_ORIGINAL_UNICAST_NPDU;
        }
        header_length = bvlc_encode_header(
            bvlc, (uint16_t)sizeof(bvlc), message_type,
            (uint16_t)(npdu_length + 4u));
        if (header_length != 4) return 0;
        memcpy(bvlc + header_length, npdu, npdu_length);
        return bip_send_mpdu(&destination, bvlc,
            (uint16_t)(npdu_length + (uint16_t)header_length)) > 0;
    }
    return 0;
}

int avic_bacnet_network_link_register_foreign_device(
    avic_bacnet_network_link *link,
    const BACNET_IP_ADDRESS *bbmd,
    uint16_t lifetime_seconds)
{
    uint8_t bvlc[6];
    int header_length;

    /* Foreign-device registration is BACnet/IP only. A zero TTL is not
     * accepted here: Station must use an explicit, protocol-defined
     * unregister operation rather than accidentally renewing with TTL=0. */
    if (link == NULL || link->transport != AVIC_BACNET_LINK_IP ||
        bbmd == NULL || bbmd->port == 0u || lifetime_seconds == 0u) {
        return 0;
    }

    header_length = bvlc_encode_header(
        bvlc, (uint16_t)sizeof(bvlc), BVLC_REGISTER_FOREIGN_DEVICE, 6u);
    if (header_length != 4) {
        return 0;
    }

    /* BVLC TTL is an unsigned 16-bit network-byte-order value. */
    bvlc[4] = (uint8_t)(lifetime_seconds >> 8);
    bvlc[5] = (uint8_t)(lifetime_seconds & 0xffu);
    return bip_send_mpdu(bbmd, bvlc, (uint16_t)sizeof(bvlc)) > 0;
}

uint16_t avic_bacnet_network_link_receive(
    avic_bacnet_network_link *link,
    BACNET_ADDRESS *source,
    uint8_t *npdu,
    uint16_t capacity)
{
    if (link == NULL || source == NULL || npdu == NULL || capacity == 0u)
        return 0u;
    memset(source, 0, sizeof(*source));
    if (link->transport == AVIC_BACNET_LINK_IP)
        return bip_receive(source, npdu, capacity, 0u);
    if (link->transport == AVIC_BACNET_LINK_MSTP &&
        link->mstp_session != NULL && link->generation != 0u)
        return avic_mstp_dlmstp_port_poll(
            link->mstp_session, link->generation, source, npdu, capacity);
    return 0u;
}
