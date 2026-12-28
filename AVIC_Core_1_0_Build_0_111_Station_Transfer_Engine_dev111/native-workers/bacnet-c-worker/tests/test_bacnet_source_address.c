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

static void test_routed_identity_ignores_next_hop_router_mac(void)
{
    BACNET_ADDRESS first;
    BACNET_ADDRESS alternate_route;
    BACNET_ADDRESS different_station;
    memset(&first, 0, sizeof(first));
    memset(&alternate_route, 0, sizeof(alternate_route));
    memset(&different_station, 0, sizeof(different_station));

    first.net = 200u;
    first.len = 1u;
    first.adr[0] = 17u;

    alternate_route.net = 200u;
    alternate_route.len = 1u;
    alternate_route.adr[0] = 17u;
    alternate_route.mac_len = 6u;
    alternate_route.mac[0] = 10u;
    alternate_route.mac[1] = 0u;
    alternate_route.mac[2] = 0u;
    alternate_route.mac[3] = 1u;
    alternate_route.mac[4] = 0xBAu;
    alternate_route.mac[5] = 0xC0u;

    different_station.net = 200u;
    different_station.len = 1u;
    different_station.adr[0] = 18u;

    assert(avic_bacnet_source_address_same(&first, &alternate_route));
    assert(!avic_bacnet_source_address_same(&first, &different_station));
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
    test_routed_identity_ignores_next_hop_router_mac();
    test_invalid_routed_and_broadcast_sources_are_rejected();
    puts("BACnet local/routed source address validation: PASS");
    return 0;
}
