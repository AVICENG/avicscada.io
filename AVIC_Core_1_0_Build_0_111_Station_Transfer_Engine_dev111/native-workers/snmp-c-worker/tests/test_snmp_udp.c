#include "snmp_udp.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
int main(void) {
    avic_snmp_udp transport;
    uint8_t request[1] = {0x30u}, response[16];
    size_t response_length = 0;
    memset(&transport, 0, sizeof(transport));
    assert(avic_snmp_udp_open(NULL, "127.0.0.1", 161u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, NULL, 161u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", 0u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", 161u, 1u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", 161u, 100u) ==
           AVIC_SNMP_UDP_OK);
    assert(transport.open);
    avic_snmp_udp_close(&transport);
    assert(!transport.open);
    assert(avic_snmp_udp_exchange(&transport, request, sizeof(request),
                                  response, sizeof(response),
                                  &response_length) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    avic_snmp_udp_close(&transport);
    assert(!transport.open);
    assert(avic_snmp_udp_exchange(&transport, request, sizeof(request),
                                  response, sizeof(response),
                                  &response_length) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    avic_snmp_udp_close(&transport);
    puts("SNMP UDP transport tests passed");
    return 0;
}
