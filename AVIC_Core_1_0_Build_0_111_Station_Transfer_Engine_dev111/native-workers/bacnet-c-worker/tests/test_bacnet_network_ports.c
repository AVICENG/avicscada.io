#include "bacnet_network_ports.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static void test_one_shared_network_keeps_ip_and_mstp_ports_separate(void)
{
    avic_bacnet_network_ports ports;
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/uplink", 100,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-1", 200,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) == AVIC_BACNET_PORTS_OK);
    assert(ports.count == 2u);
    assert(avic_bacnet_network_ports_enabled_count(&ports) == 2u);
    assert(avic_bacnet_network_ports_by_network(&ports, 100)->transport ==
        AVIC_BACNET_PORT_IP);
    assert(avic_bacnet_network_ports_by_id(&ports, "mstp/floor-1")->serial_handle ==
        (intptr_t)198);
}

static void test_duplicate_network_id_and_serial_are_rejected(void)
{
    avic_bacnet_network_ports ports;
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/a", 10,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/a", 11,
        AVIC_BACNET_PORT_MSTP, (intptr_t)199, 1u) ==
        AVIC_BACNET_PORTS_DUPLICATE_ID);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/b", 10,
        AVIC_BACNET_PORT_MSTP, (intptr_t)199, 1u) ==
        AVIC_BACNET_PORTS_DUPLICATE_NETWORK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/c", 12,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) ==
        AVIC_BACNET_PORTS_DUPLICATE_SERIAL_HANDLE);
}

static void test_transport_handle_contract_is_fail_closed(void)
{
    avic_bacnet_network_ports ports;
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/no-fd", 1,
        AVIC_BACNET_PORT_MSTP, (intptr_t)-1, 1u) ==
        AVIC_BACNET_PORTS_MISSING_SERIAL_HANDLE);
    assert(avic_bacnet_network_ports_add(&ports, "ip/with-fd", 2,
        AVIC_BACNET_PORT_IP, (intptr_t)198, 1u) ==
        AVIC_BACNET_PORTS_UNEXPECTED_SERIAL_HANDLE);
    assert(avic_bacnet_network_ports_add(&ports, "bad id", 3,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) ==
        AVIC_BACNET_PORTS_INVALID_ARGUMENT);
    assert(avic_bacnet_network_ports_add(&ports, "ip/reserved", 65535,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) ==
        AVIC_BACNET_PORTS_INVALID_NETWORK_NUMBER);
    assert(avic_bacnet_network_ports_add(&ports, "ip/zero-network", 0,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) ==
        AVIC_BACNET_PORTS_INVALID_NETWORK_NUMBER);
}

static void test_disabled_port_is_retained_but_not_scheduled(void)
{
    avic_bacnet_network_ports ports;
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/disabled", 10,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 0u) == AVIC_BACNET_PORTS_OK);
    assert(ports.count == 1u);
    assert(avic_bacnet_network_ports_enabled_count(&ports) == 0u);
    assert(avic_bacnet_network_ports_at(&ports, 1u) == NULL);
}

static void test_runtime_port_failure_updates_registry_without_removing_identity(void)
{
    avic_bacnet_network_ports ports;
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/uplink", 100,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-1", 200,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_enabled_count(&ports) == 2u);
    assert(avic_bacnet_network_ports_set_enabled(&ports, 200u, 0u) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_enabled_count(&ports) == 1u);
    assert(avic_bacnet_network_ports_by_id(&ports, "mstp/floor-1") != NULL);
    assert(avic_bacnet_network_ports_by_network(&ports, 200u)->enabled == 0u);
    assert(avic_bacnet_network_ports_set_enabled(&ports, 999u, 0u) ==
        AVIC_BACNET_PORTS_NOT_FOUND);
    assert(avic_bacnet_network_ports_set_enabled(&ports, 100u, 2u) ==
        AVIC_BACNET_PORTS_INVALID_ARGUMENT);
}

static void test_runtime_gate_accepts_one_ip_plus_multiple_mstp_links(void)
{
    avic_bacnet_network_ports ports;
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/default", 1,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-1", 200,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-2", 201,
        AVIC_BACNET_PORT_MSTP, (intptr_t)199, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-3", 202,
        AVIC_BACNET_PORT_MSTP, (intptr_t)200, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-4", 203,
        AVIC_BACNET_PORT_MSTP, (intptr_t)201, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-5", 204,
        AVIC_BACNET_PORT_MSTP, (intptr_t)202, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/floor-6", 205,
        AVIC_BACNET_PORT_MSTP, (intptr_t)203, 1u) == AVIC_BACNET_PORTS_OK);
    assert(ports.count == 7u);
    assert(avic_bacnet_network_ports_enabled_count(&ports) == 7u);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_OK);

    assert(avic_bacnet_network_ports_set_enabled(&ports, 200u, 0u) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_OK);

    /* A disabled IP port remains in the Station registry, but must not be
     * counted as a live datalink when the MS/TP transport starts. */
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/standby", 10,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 0u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/active", 20,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) == AVIC_BACNET_PORTS_OK);
    assert(ports.count == 2u);
    assert(avic_bacnet_network_ports_enabled_count(&ports) == 1u);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_OK);

    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/one", 10,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "ip/two", 11,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_UNSUPPORTED_RUNTIME_TOPOLOGY);

    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/only", 200,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/second", 201,
        AVIC_BACNET_PORT_MSTP, (intptr_t)199, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_set_enabled(&ports, 200u, 0u) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_set_enabled(&ports, 201u, 0u) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_UNSUPPORTED_RUNTIME_TOPOLOGY);
}

static void test_two_rj45_and_two_rs485_fit_registry_but_fail_runtime_closed(void)
{
    avic_bacnet_network_ports ports;
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/eth0", 100,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "ip/eth1", 101,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/rs485-0", 200,
        AVIC_BACNET_PORT_MSTP, (intptr_t)198, 1u) == AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/rs485-1", 201,
        AVIC_BACNET_PORT_MSTP, (intptr_t)199, 1u) == AVIC_BACNET_PORTS_OK);
    assert(ports.count == 4u);
    assert(avic_bacnet_network_ports_enabled_count(&ports) == 4u);
    assert(avic_bacnet_network_ports_by_network(&ports, 101u)->transport ==
        AVIC_BACNET_PORT_IP);
    assert(avic_bacnet_network_ports_by_id(&ports, "mstp/rs485-1")->serial_handle ==
        (intptr_t)199);

    /* Registry capacity is not proof of live transport support. The current
     * BACnet/IP stack uses one process-global BIP socket, so two enabled RJ45
     * links must not pass runtime admission until independent link contexts
     * are implemented and exercised end-to-end. */
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_UNSUPPORTED_RUNTIME_TOPOLOGY);

    /* A second RJ45 link may be configured but disabled. Only enabled links
     * consume the one available global BIP datalink. */
    assert(avic_bacnet_network_ports_set_enabled(&ports, 101u, 0u) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_OK);
}

static void test_worker_capacity_supports_one_ip_and_maximum_mstp_set(void)
{
    avic_bacnet_network_ports ports;
    char id[32];
    avic_bacnet_network_ports_init(&ports);
    assert(avic_bacnet_network_ports_add(&ports, "ip/uplink", 1u,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    for (unsigned i = 0u; i < AVIC_BACNET_MAX_NETWORK_PORTS - 1u; ++i) {
        (void)snprintf(id, sizeof(id), "mstp/port-%03u", i);
        assert(avic_bacnet_network_ports_add(&ports, id,
            (uint16_t)(i + 2u), AVIC_BACNET_PORT_MSTP,
            (intptr_t)i, 1u) == AVIC_BACNET_PORTS_OK);
    }
    assert(ports.count == AVIC_BACNET_MAX_NETWORK_PORTS);
    assert(avic_bacnet_network_ports_enabled_count(&ports) ==
        AVIC_BACNET_MAX_NETWORK_PORTS);
    assert(avic_bacnet_network_ports_validate_runtime_topology(&ports) ==
        AVIC_BACNET_PORTS_OK);
    assert(avic_bacnet_network_ports_add(&ports, "mstp/overflow", 1000u,
        AVIC_BACNET_PORT_MSTP, (intptr_t)999, 1u) ==
        AVIC_BACNET_PORTS_CAPACITY);
}

static void test_capacity_is_bounded(void)
{
    avic_bacnet_network_ports ports;
    char id[32];
    avic_bacnet_network_ports_init(&ports);
    for (unsigned i = 0u; i < AVIC_BACNET_MAX_NETWORK_PORTS; ++i) {
        (void)snprintf(id, sizeof(id), "ip/port-%u", i);
        assert(avic_bacnet_network_ports_add(&ports, id, (uint16_t)(i + 1u),
            AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_OK);
    }
    assert(avic_bacnet_network_ports_add(&ports, "ip/overflow", 1000,
        AVIC_BACNET_PORT_IP, (intptr_t)-1, 1u) == AVIC_BACNET_PORTS_CAPACITY);
}

int main(void)
{
    test_one_shared_network_keeps_ip_and_mstp_ports_separate();
    test_duplicate_network_id_and_serial_are_rejected();
    test_transport_handle_contract_is_fail_closed();
    test_disabled_port_is_retained_but_not_scheduled();
    test_capacity_is_bounded();
    test_two_rj45_and_two_rs485_fit_registry_but_fail_runtime_closed();
    test_runtime_port_failure_updates_registry_without_removing_identity();
    test_runtime_gate_accepts_one_ip_plus_multiple_mstp_links();
    test_worker_capacity_supports_one_ip_and_maximum_mstp_set();
    puts("BACnet Network port registry tests passed");
    return 0;
}
