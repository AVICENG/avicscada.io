#include "bacnet_source_address.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static void test_local_station_requires_link_mac(void)
{
    BACNET_ADDRESS address;
    memset(&address, 0, sizeof(address));
    assert(!avic_bacnet_source_address_is_unicast(&address));

    address.mac_len = 6u;
    address.mac[0] = 192u;
    address.mac[1] = 0u;
    address.mac[2] = 2u;
    address.mac[3] = 10u;
    address.mac[4] = 0xBAu;
    address.mac[5] = 0xC0u;
    assert(avic_bacnet_source_address_is_unicast(&address));

    address.mac_len = (uint8_t)(MAX_MAC_LEN + 1u);
    assert(!avic_bacnet_source_address_is_unicast(&address));
}

static void test_routed_station_uses_snet_sadr_without_local_mac(void)
{
    BACNET_ADDRESS address;
    memset(&address, 0, sizeof(address));
    address.net = 200u;
    address.len = 1u;
    address.adr[0] = 17u;

    /* SNET/SADR is the remote station identity. The next-hop MAC is resolved
     * by the shared BACnet Network Layer, so mac_len may be zero here. */
    assert(avic_bacnet_source_address_is_unicast(&address));

    address.mac_len = 6u;
    address.mac[0] = 1u; /* optional resolved next-hop router */
    assert(avic_bacnet_source_address_is_unicast(&address));
}

static void test_invalid_routed_and_broadcast_sources_are_rejected(void)
{
    BACNET_ADDRESS address;
    memset(&address, 0, sizeof(address));
    address.net = 200u;
    assert(!avic_bacnet_source_address_is_unicast(&address));

    address.len = (uint8_t)(MAX_MAC_LEN + 1u);
    assert(!avic_bacnet_source_address_is_unicast(&address));

    memset(&address, 0, sizeof(address));
    address.net = BACNET_BROADCAST_NETWORK;
    address.len = 1u;
    address.adr[0] = 0xFFu;
    assert(!avic_bacnet_source_address_is_unicast(&address));
}

int main(void)
{
    test_local_station_requires_link_mac();
    test_routed_station_uses_snet_sadr_without_local_mac();
    test_invalid_routed_and_broadcast_sources_are_rejected();
    puts("BACnet local/routed source address validation: PASS");
    return 0;
}
