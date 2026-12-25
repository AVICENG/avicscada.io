#ifndef AVIC_BACNET_SOURCE_ADDRESS_H
#define AVIC_BACNET_SOURCE_ADDRESS_H

#include "bacnet/bacdef.h"
#include "bacnet/bacaddr.h"

/*
 * BACnet remote station addresses are represented by SNET/SADR (net/len/adr).
 * The next-hop MAC may be absent until the shared Network Layer resolves the
 * route. Local station addresses instead require a link-layer MAC.
 */
static inline int avic_bacnet_source_address_is_unicast(
    const BACNET_ADDRESS *source)
{
    if (!source || source->len > MAX_MAC_LEN ||
        source->mac_len > MAX_MAC_LEN ||
        source->net == BACNET_BROADCAST_NETWORK) {
        return 0;
    }
    if (source->net != 0u) {
        return source->len != 0u;
    }
    return source->mac_len != 0u;
}

#endif
