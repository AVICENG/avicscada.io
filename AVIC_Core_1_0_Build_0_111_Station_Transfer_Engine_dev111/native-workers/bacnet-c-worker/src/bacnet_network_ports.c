#include "bacnet_network_ports.h"

#include <string.h>

static int valid_port_id(const char *value)
{
    size_t length = 0u;
    if (value == NULL) return 0;
    length = strlen(value);
    if (length == 0u || length > AVIC_BACNET_MAX_PORT_ID_BYTES) return 0;
    for (size_t i = 0u; i < length; ++i) {
        unsigned char ch = (unsigned char)value[i];
        if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') ||
              (ch >= '0' && ch <= '9') || ch == '.' || ch == '_' ||
              ch == ':' || ch == '-' || ch == '/')) return 0;
    }
    return 1;
}

void avic_bacnet_network_ports_init(avic_bacnet_network_ports *ports)
{
    if (ports != NULL) {
        memset(ports, 0, sizeof(*ports));
    }
}

avic_bacnet_ports_status avic_bacnet_network_ports_add(
    avic_bacnet_network_ports *ports,
    const char *port_id,
    uint16_t network_number,
    avic_bacnet_port_transport transport,
    intptr_t inherited_serial_handle,
    unsigned enabled)
{
    avic_bacnet_network_port *entry;
    if (ports == NULL || !valid_port_id(port_id) || enabled > 1u)
        return AVIC_BACNET_PORTS_INVALID_ARGUMENT;
    if (network_number == 0u || network_number > AVIC_BACNET_MAX_NETWORK_NUMBER)
        return AVIC_BACNET_PORTS_INVALID_NETWORK_NUMBER;
    if (transport == AVIC_BACNET_PORT_MSTP) {
        if (inherited_serial_handle < 0)
            return AVIC_BACNET_PORTS_MISSING_SERIAL_HANDLE;
    } else if (transport == AVIC_BACNET_PORT_IP) {
        if (inherited_serial_handle >= 0)
            return AVIC_BACNET_PORTS_UNEXPECTED_SERIAL_HANDLE;
    } else {
        return AVIC_BACNET_PORTS_INVALID_TRANSPORT;
    }
    if (ports->count >= AVIC_BACNET_MAX_NETWORK_PORTS)
        return AVIC_BACNET_PORTS_CAPACITY;
    for (size_t i = 0u; i < ports->count; ++i) {
        const avic_bacnet_network_port *existing = &ports->items[i];
        if (strcmp(existing->port_id, port_id) == 0)
            return AVIC_BACNET_PORTS_DUPLICATE_ID;
        if (existing->network_number == network_number)
            return AVIC_BACNET_PORTS_DUPLICATE_NETWORK;
        if (transport == AVIC_BACNET_PORT_MSTP &&
            existing->transport == AVIC_BACNET_PORT_MSTP &&
            existing->serial_handle == inherited_serial_handle)
            return AVIC_BACNET_PORTS_DUPLICATE_SERIAL_HANDLE;
    }
    entry = &ports->items[ports->count];
    memset(entry, 0, sizeof(*entry));
    memcpy(entry->port_id, port_id, strlen(port_id) + 1u);
    entry->network_number = network_number;
    entry->transport = transport;
    entry->serial_handle = inherited_serial_handle;
    entry->enabled = enabled;
    ++ports->count;
    return AVIC_BACNET_PORTS_OK;
}

const avic_bacnet_network_port *avic_bacnet_network_ports_by_id(
    const avic_bacnet_network_ports *ports, const char *port_id)
{
    if (ports == NULL || port_id == NULL) return NULL;
    for (size_t i = 0u; i < ports->count; ++i) {
        if (strcmp(ports->items[i].port_id, port_id) == 0)
            return &ports->items[i];
    }
    return NULL;
}

const avic_bacnet_network_port *avic_bacnet_network_ports_by_network(
    const avic_bacnet_network_ports *ports, uint16_t network_number)
{
    if (ports == NULL) return NULL;
    for (size_t i = 0u; i < ports->count; ++i) {
        if (ports->items[i].network_number == network_number)
            return &ports->items[i];
    }
    return NULL;
}

const avic_bacnet_network_port *avic_bacnet_network_ports_at(
    const avic_bacnet_network_ports *ports, size_t index)
{
    if (ports == NULL || index >= ports->count) return NULL;
    return &ports->items[index];
}

avic_bacnet_ports_status avic_bacnet_network_ports_set_enabled(
    avic_bacnet_network_ports *ports, uint16_t network_number, unsigned enabled)
{
    if (ports == NULL || network_number == 0u || enabled > 1u)
        return AVIC_BACNET_PORTS_INVALID_ARGUMENT;
    for (size_t i = 0u; i < ports->count; ++i) {
        avic_bacnet_network_port *port = &ports->items[i];
        if (port->network_number == network_number) {
            port->enabled = enabled;
            return AVIC_BACNET_PORTS_OK;
        }
    }
    return AVIC_BACNET_PORTS_NOT_FOUND;
}

size_t avic_bacnet_network_ports_enabled_count(
    const avic_bacnet_network_ports *ports)
{
    size_t count = 0u;
    if (ports == NULL) return 0u;
    for (size_t i = 0u; i < ports->count; ++i)
        if (ports->items[i].enabled != 0u) ++count;
    return count;
}

avic_bacnet_ports_status avic_bacnet_network_ports_validate_runtime_topology(
    const avic_bacnet_network_ports *ports)
{
    size_t enabled_ports = 0u;
    size_t enabled_ip = 0u;
    if (ports == NULL) return AVIC_BACNET_PORTS_INVALID_ARGUMENT;
    for (size_t i = 0u; i < ports->count; ++i) {
        const avic_bacnet_network_port *port = &ports->items[i];
        if (port->enabled == 0u) continue;
        ++enabled_ports;
        if (port->network_number == 0u ||
            (port->transport != AVIC_BACNET_PORT_IP &&
             port->transport != AVIC_BACNET_PORT_MSTP)) {
            return AVIC_BACNET_PORTS_UNSUPPORTED_RUNTIME_TOPOLOGY;
        }
        if (port->transport == AVIC_BACNET_PORT_IP) ++enabled_ip;
    }
    /* Runtime admission is deliberately stricter than registry capacity:
     * the linked BACnet stack exposes one process-global BIP datalink. Until
     * per-IP socket/BVLC contexts are implemented, admitting a second enabled
     * IP port would create a configured-but-unserviced network. MS/TP links
     * remain independent Supervisor-owned serial sessions. */
    if (enabled_ports == 0u || enabled_ip > 1u)
        return AVIC_BACNET_PORTS_UNSUPPORTED_RUNTIME_TOPOLOGY;
    return AVIC_BACNET_PORTS_OK;
}

const char *avic_bacnet_ports_status_string(avic_bacnet_ports_status status)
{
    switch (status) {
    case AVIC_BACNET_PORTS_OK: return "ok";
    case AVIC_BACNET_PORTS_INVALID_ARGUMENT: return "invalid-argument";
    case AVIC_BACNET_PORTS_CAPACITY: return "capacity-exceeded";
    case AVIC_BACNET_PORTS_DUPLICATE_ID: return "duplicate-port-id";
    case AVIC_BACNET_PORTS_DUPLICATE_NETWORK: return "duplicate-network-number";
    case AVIC_BACNET_PORTS_DUPLICATE_SERIAL_HANDLE: return "duplicate-serial-handle";
    case AVIC_BACNET_PORTS_INVALID_TRANSPORT: return "invalid-transport";
    case AVIC_BACNET_PORTS_INVALID_NETWORK_NUMBER: return "invalid-network-number";
    case AVIC_BACNET_PORTS_MISSING_SERIAL_HANDLE: return "missing-serial-handle";
    case AVIC_BACNET_PORTS_UNEXPECTED_SERIAL_HANDLE: return "unexpected-serial-handle";
    case AVIC_BACNET_PORTS_NOT_FOUND: return "not-found";
    case AVIC_BACNET_PORTS_UNSUPPORTED_RUNTIME_TOPOLOGY: return "unsupported-runtime-topology";
    default: return "unknown";
    }
}
