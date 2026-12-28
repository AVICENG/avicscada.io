#ifndef AVIC_BACNET_NETWORK_LINK_H
#define AVIC_BACNET_NETWORK_LINK_H

#include <stdint.h>
#include "bacnet/bacdef.h"
#include "bacnet/datalink/bip.h"
#include "mstp_dlmstp_port.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef enum avic_bacnet_link_transport {
    AVIC_BACNET_LINK_IP = 1,
    AVIC_BACNET_LINK_MSTP = 2
} avic_bacnet_link_transport;

typedef struct avic_bacnet_network_link {
    avic_bacnet_link_transport transport;
    avic_mstp_dlmstp_port *mstp_session;
    uint64_t generation;
} avic_bacnet_network_link;

void avic_bacnet_network_link_init_ip(avic_bacnet_network_link *link);
void avic_bacnet_network_link_init_mstp(
    avic_bacnet_network_link *link,
    avic_mstp_dlmstp_port *session,
    uint64_t generation);

/* Raw NPDU egress callback for avic_bacnet_network_layer_add_port(). */
int avic_bacnet_network_link_send(
    void *context,
    const BACNET_ADDRESS *link_destination,
    const uint8_t *npdu,
    uint16_t npdu_length);

/* Send BVLC Register-Foreign-Device to the configured BBMD. The caller
 * owns retry/renewal scheduling and generation fencing in Station. */
int avic_bacnet_network_link_register_foreign_device(
    avic_bacnet_network_link *link,
    const BACNET_IP_ADDRESS *bbmd,
    uint16_t lifetime_seconds);

/* Non-blocking receive. Returns an NPDU length, or zero when no frame exists. */
uint16_t avic_bacnet_network_link_receive(
    avic_bacnet_network_link *link,
    BACNET_ADDRESS *source,
    uint8_t *npdu,
    uint16_t capacity);

#ifdef __cplusplus
}
#endif
#endif
