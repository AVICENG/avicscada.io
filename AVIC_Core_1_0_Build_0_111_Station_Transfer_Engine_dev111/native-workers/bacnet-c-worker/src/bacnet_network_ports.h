#ifndef AVIC_BACNET_NETWORK_PORTS_H
#define AVIC_BACNET_NETWORK_PORTS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_BACNET_MAX_NETWORK_PORTS 255u
#define AVIC_BACNET_MAX_PORT_ID_BYTES 128u
#define AVIC_BACNET_MAX_NETWORK_NUMBER 65534u

typedef enum avic_bacnet_port_transport {
    AVIC_BACNET_PORT_IP = 1,
    AVIC_BACNET_PORT_MSTP = 2
} avic_bacnet_port_transport;

typedef enum avic_bacnet_ports_status {
    AVIC_BACNET_PORTS_OK = 0,
    AVIC_BACNET_PORTS_INVALID_ARGUMENT,
    AVIC_BACNET_PORTS_CAPACITY,
    AVIC_BACNET_PORTS_DUPLICATE_ID,
    AVIC_BACNET_PORTS_DUPLICATE_NETWORK,
    AVIC_BACNET_PORTS_DUPLICATE_SERIAL_HANDLE,
    AVIC_BACNET_PORTS_INVALID_TRANSPORT,
    AVIC_BACNET_PORTS_INVALID_NETWORK_NUMBER,
    AVIC_BACNET_PORTS_MISSING_SERIAL_HANDLE,
    AVIC_BACNET_PORTS_UNEXPECTED_SERIAL_HANDLE,
    AVIC_BACNET_PORTS_NOT_FOUND,
    AVIC_BACNET_PORTS_UNSUPPORTED_RUNTIME_TOPOLOGY
} avic_bacnet_ports_status;

typedef struct avic_bacnet_network_port {
    char port_id[AVIC_BACNET_MAX_PORT_ID_BYTES + 1u];
    uint16_t network_number;
    avic_bacnet_port_transport transport;
    intptr_t serial_handle;
    unsigned enabled;
} avic_bacnet_network_port;

typedef struct avic_bacnet_network_ports {
    avic_bacnet_network_port items[AVIC_BACNET_MAX_NETWORK_PORTS];
    size_t count;
} avic_bacnet_network_ports;

/* Pure in-memory Network Layer port registry. It never opens or closes FDs. */
void avic_bacnet_network_ports_init(avic_bacnet_network_ports *ports);
avic_bacnet_ports_status avic_bacnet_network_ports_add(
    avic_bacnet_network_ports *ports,
    const char *port_id,
    uint16_t network_number,
    avic_bacnet_port_transport transport,
    intptr_t inherited_serial_handle,
    unsigned enabled);
const avic_bacnet_network_port *avic_bacnet_network_ports_by_id(
    const avic_bacnet_network_ports *ports, const char *port_id);
const avic_bacnet_network_port *avic_bacnet_network_ports_by_network(
    const avic_bacnet_network_ports *ports, uint16_t network_number);
const avic_bacnet_network_port *avic_bacnet_network_ports_at(
    const avic_bacnet_network_ports *ports, size_t index);
size_t avic_bacnet_network_ports_enabled_count(
    const avic_bacnet_network_ports *ports);
avic_bacnet_ports_status avic_bacnet_network_ports_set_enabled(
    avic_bacnet_network_ports *ports, uint16_t network_number, unsigned enabled);
/* Registry capacity is independent of runtime support. The current Worker
 * supports one global BACnet/IP datalink plus independent MS/TP sessions.
 * A second enabled IP port must remain fail-closed until each IP link owns
 * an independent socket, BVLC state, RX/TX path, and ingress identity. */
avic_bacnet_ports_status avic_bacnet_network_ports_validate_runtime_topology(
    const avic_bacnet_network_ports *ports);
const char *avic_bacnet_ports_status_string(avic_bacnet_ports_status status);

#ifdef __cplusplus
}
#endif
#endif
