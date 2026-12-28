#include "bacnet_server_cov_transport.h"

#include "bacnet/basic/tsm/tsm.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <string.h>

static BACNET_ADDRESS make_address(uint8_t mac0, uint8_t mac1, uint16_t network)
{
    BACNET_ADDRESS address;
    memset(&address, 0, sizeof(address));
    address.net = network;
    address.len = 0u;
    address.mac_len = 6u;
    address.mac[0] = mac0;
    address.mac[1] = mac1;
    address.mac[2] = 0x03u;
    address.mac[3] = 0x04u;
    address.mac[4] = 0x05u;
    address.mac[5] = 0x06u;
    return address;
}

static void test_ack_requires_exact_source_and_invoke_id(void)
{
    BACNET_ADDRESS destination = make_address(0xc0u, 0x00u, 3001u);
    BACNET_ADDRESS wrong_mac = make_address(0xc0u, 0x01u, 0u);
    BACNET_ADDRESS wrong_network = make_address(0xc0u, 0x00u, 7u);
    avic_bacnet_cov_transport_event_t event;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(&destination, 17u, 7001u));
    avic_bacnet_cov_transport_simple_ack(&wrong_mac, 17u);
    avic_bacnet_cov_transport_simple_ack(&wrong_network, 17u);
    avic_bacnet_cov_transport_simple_ack(&destination, 18u);
    assert(!avic_bacnet_cov_transport_take_event(&event));
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);

    avic_bacnet_cov_transport_simple_ack(&destination, 17u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 7001u);
    assert(event.invoke_id == 17u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(event.reason == 0u);
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);

    /* A duplicate ACK cannot complete a later delivery or create a second event. */
    avic_bacnet_cov_transport_simple_ack(&destination, 17u);
    assert(!avic_bacnet_cov_transport_take_event(&event));
}

static void test_routed_mstp_ack_matches_original_sadr_not_router_mac(void)
{
    BACNET_ADDRESS destination = { 0 };
    BACNET_ADDRESS routed_source = { 0 };
    avic_bacnet_cov_transport_event_t event;

    destination.net = 2001u;
    destination.len = 1u;
    destination.adr[0] = 42u;
    destination.mac_len = 1u;
    destination.mac[0] = 42u;

    routed_source.net = 2001u;
    routed_source.len = 1u;
    routed_source.adr[0] = 42u; /* Original MS/TP peer in SADR. */
    routed_source.mac_len = 1u;
    routed_source.mac[0] = 9u;  /* Previous-hop router MAC. */

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(
        &destination, 18u, 7002u));
    avic_bacnet_cov_transport_simple_ack(&routed_source, 18u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 7002u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);
}

static void test_routed_bacnet_ip_ack_matches_original_sadr_not_router_mac(void)
{
    BACNET_ADDRESS destination = { 0 };
    BACNET_ADDRESS routed_source = { 0 };
    avic_bacnet_cov_transport_event_t event;

    destination.net = 3001u;
    destination.len = 6u;
    destination.mac_len = 6u;
    destination.mac[0] = 192u;
    destination.mac[1] = 0u;
    destination.mac[2] = 2u;
    destination.mac[3] = 42u;
    destination.mac[4] = 0xbau;
    destination.mac[5] = 0xc0u;
    memcpy(destination.adr, destination.mac, 6u);

    routed_source.net = 3001u;
    routed_source.len = 6u;
    memcpy(routed_source.adr, destination.mac, 6u);
    routed_source.mac_len = 6u;
    routed_source.mac[0] = 10u; /* Previous-hop router, not subscriber. */
    routed_source.mac[1] = 0u;
    routed_source.mac[2] = 0u;
    routed_source.mac[3] = 1u;
    routed_source.mac[4] = 0xbau;
    routed_source.mac[5] = 0xc0u;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(
        &destination, 19u, 7003u));
    avic_bacnet_cov_transport_simple_ack(&routed_source, 19u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 7003u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);
}

static void test_routed_ack_rejects_direct_mac_alias(void)
{
    BACNET_ADDRESS destination = { 0 };
    BACNET_ADDRESS direct_alias = { 0 };
    BACNET_ADDRESS routed_source = { 0 };
    avic_bacnet_cov_transport_event_t event;

    destination.net = 2001u;
    destination.len = 1u;
    destination.adr[0] = 42u;
    destination.mac_len = 1u;
    destination.mac[0] = 9u; /* Previous-hop router, not remote SADR. */

    /* Same SADR octet is not enough: a direct MAC is not the router MAC. */
    direct_alias.net = 2001u;
    direct_alias.mac_len = 1u;
    direct_alias.mac[0] = 42u;

    routed_source.net = 2001u;
    routed_source.len = 1u;
    routed_source.adr[0] = 42u;
    routed_source.mac_len = 1u;
    routed_source.mac[0] = 9u; /* Previous-hop router. */

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(&destination, 22u, 7006u));
    avic_bacnet_cov_transport_simple_ack(&direct_alias, 22u);
    assert(!avic_bacnet_cov_transport_take_event(&event));
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);

    avic_bacnet_cov_transport_simple_ack(&routed_source, 22u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 7006u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);
}

static void test_unqualified_ip_ack_requires_configured_ip_network(void)
{
    BACNET_ADDRESS lease_destination = { 0 };
    BACNET_ADDRESS unqualified_source = { 0 };
    avic_bacnet_cov_transport_event_t event;

    lease_destination.mac_len = 6u;
    lease_destination.mac[0] = 192u;
    lease_destination.mac[1] = 0u;
    lease_destination.mac[2] = 2u;
    lease_destination.mac[3] = 10u;
    lease_destination.mac[4] = 0xbau;
    lease_destination.mac[5] = 0xc0u;
    unqualified_source.mac_len = 6u;
    memcpy(unqualified_source.mac, lease_destination.mac, 6u);

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_set_default_ip_network(0u));
    assert(avic_bacnet_cov_transport_test_track(
        &lease_destination, 24u, 7008u));
    avic_bacnet_cov_transport_simple_ack(&unqualified_source, 24u);
    assert(!avic_bacnet_cov_transport_take_event(&event));
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);
    avic_bacnet_cov_transport_reset();
}

static void test_unqualified_ip_ack_matches_resolved_ingress_network(void)
{
    BACNET_ADDRESS lease_destination = { 0 };
    BACNET_ADDRESS ingress_source = { 0 };
    avic_bacnet_cov_transport_event_t event;

    /* Station stores an ordinary IPv4 subscriber as address+UDP port, with
     * no BACnet network qualifier. The Worker resolves it onto network 3001;
     * the received ACK is annotated with that port's ingress network. */
    lease_destination.net = 0u;
    lease_destination.mac_len = 6u;
    lease_destination.mac[0] = 192u;
    lease_destination.mac[1] = 0u;
    lease_destination.mac[2] = 2u;
    lease_destination.mac[3] = 10u;
    lease_destination.mac[4] = 0xbau;
    lease_destination.mac[5] = 0xc0u;

    ingress_source.net = 3001u;
    ingress_source.mac_len = 6u;
    memcpy(ingress_source.mac, lease_destination.mac, 6u);

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_set_default_ip_network(3001u));
    BACNET_ADDRESS wrong_ingress = ingress_source;
    wrong_ingress.net = 3002u;
    assert(avic_bacnet_cov_transport_test_track(
        &lease_destination, 23u, 7007u));
    avic_bacnet_cov_transport_simple_ack(&wrong_ingress, 23u);
    assert(!avic_bacnet_cov_transport_take_event(&event));
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);
    avic_bacnet_cov_transport_simple_ack(&ingress_source, 23u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 7007u);
    assert(event.invoke_id == 23u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);
}

static void test_direct_peer_ack_matches_network_address_and_link_mac(void)
{
    BACNET_ADDRESS mstp_destination = { 0 };
    BACNET_ADDRESS mstp_source = { 0 };
    BACNET_ADDRESS ip_destination = { 0 };
    BACNET_ADDRESS ip_source = { 0 };
    avic_bacnet_cov_transport_event_t event;

    mstp_destination.net = 2001u;
    /* The COV lease codec retains the network-qualified one-octet DADR. */
    mstp_destination.len = 1u;
    mstp_destination.adr[0] = 42u;
    mstp_destination.mac_len = 1u;
    mstp_destination.mac[0] = 42u;
    /* The receive-side direct peer has only the ingress network + link MAC. */
    mstp_source.net = 2001u;
    mstp_source.mac_len = 1u;
    mstp_source.mac[0] = 42u;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(
        &mstp_destination, 20u, 7004u));
    avic_bacnet_cov_transport_simple_ack(&mstp_source, 20u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 7004u);

    ip_destination.net = 3001u;
    ip_destination.len = 6u;
    ip_destination.mac_len = 6u;
    ip_destination.mac[0] = 192u;
    ip_destination.mac[1] = 0u;
    ip_destination.mac[2] = 2u;
    ip_destination.mac[3] = 10u;
    ip_destination.mac[4] = 0xbau;
    ip_destination.mac[5] = 0xc0u;
    memcpy(ip_destination.adr, ip_destination.mac, 6u);
    ip_source.net = 3001u;
    ip_source.mac_len = 6u;
    memcpy(ip_source.mac, ip_destination.mac, 6u);

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(
        &ip_destination, 21u, 7005u));
    avic_bacnet_cov_transport_simple_ack(&ip_source, 21u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 7005u);
}

static void test_failure_requires_exact_source_and_preserves_reason(void)
{
    BACNET_ADDRESS destination = make_address(0xc6u, 0x33u, 3001u);
    BACNET_ADDRESS other = make_address(0xc6u, 0x34u, 3001u);
    avic_bacnet_cov_transport_event_t event;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(&destination, 29u, 9002u));
    avic_bacnet_cov_transport_failure(&other, 29u, 5u);
    assert(!avic_bacnet_cov_transport_take_event(&event));
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);

    avic_bacnet_cov_transport_failure(&destination, 29u, 5u);
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 9002u);
    assert(event.invoke_id == 29u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_FAILED);
    assert(event.reason == 5u);
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);
}

static void test_error_reject_abort_and_timeout_reasons_are_preserved(void)
{
    const uint8_t reasons[] = { 0x02u, 0x05u, 0x09u, 0xffu };
    BACNET_ADDRESS destination = make_address(0xc0u, 0x02u, 3001u);
    avic_bacnet_cov_transport_event_t event;

    for (size_t i = 0; i < sizeof(reasons) / sizeof(reasons[0]); ++i) {
        avic_bacnet_cov_transport_reset();
        assert(avic_bacnet_cov_transport_test_track(
            &destination, (uint8_t)(40u + i), 9100u + i));
        avic_bacnet_cov_transport_failure(
            &destination, (uint8_t)(40u + i), reasons[i]);
        assert(avic_bacnet_cov_transport_take_event(&event));
        assert(event.delivery_id == 9100u + i);
        assert(event.invoke_id == (uint8_t)(40u + i));
        assert(event.result == AVIC_BACNET_COV_TRANSPORT_FAILED);
        assert(event.reason == reasons[i]);
        assert(!avic_bacnet_cov_transport_take_event(&event));
    }
}

static void test_terminal_ack_releases_owned_tsm_invoke_id(void)
{
    BACNET_ADDRESS destination = make_address(0xc0u, 0x03u, 3001u);
    avic_bacnet_cov_transport_event_t event;
    uint8_t invoke_id = 0u;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track_owned(
        &destination, 12001u, &invoke_id));
    assert(invoke_id != 0u);
    assert(!tsm_invoke_id_free(invoke_id));

    avic_bacnet_cov_transport_simple_ack(&destination, invoke_id);
    assert(tsm_invoke_id_free(invoke_id));
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 12001u);
    assert(event.invoke_id == invoke_id);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(!avic_bacnet_cov_transport_take_event(&event));
}

static void test_terminal_failure_releases_owned_tsm_invoke_id(void)
{
    BACNET_ADDRESS destination = make_address(0xc0u, 0x04u, 3001u);
    avic_bacnet_cov_transport_event_t event;
    uint8_t invoke_id = 0u;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track_owned(
        &destination, 12002u, &invoke_id));
    assert(!tsm_invoke_id_free(invoke_id));

    avic_bacnet_cov_transport_failure(&destination, invoke_id, 0x05u);
    assert(tsm_invoke_id_free(invoke_id));
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 12002u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_FAILED);
    assert(event.reason == 0x05u);
}

static void test_owned_invoke_id_released_when_event_queue_is_full(void)
{
    BACNET_ADDRESS destination = make_address(0xacU, 0x11U, 3001u);
    avic_bacnet_cov_transport_event_t event;
    uint8_t invoke_id = 0u;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track_owned(
        &destination, 12346u, &invoke_id));
    assert(invoke_id != 0u);
    assert(!tsm_invoke_id_free(invoke_id));
    for (uint64_t i = 0; i < 128u; ++i) {
        assert(avic_bacnet_cov_transport_test_push_event(21000u + i));
    }

    avic_bacnet_cov_transport_simple_ack(&destination, invoke_id);
    /* The event remains pending, but the network transaction must be freed. */
    assert(tsm_invoke_id_free(invoke_id));
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);

    assert(avic_bacnet_cov_transport_take_event(&event));
    avic_bacnet_cov_transport_tick();
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);
    for (size_t i = 0; i < 127u; ++i) {
        assert(avic_bacnet_cov_transport_take_event(&event));
    }
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 12346u);
    assert(event.invoke_id == invoke_id);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(!avic_bacnet_cov_transport_take_event(&event));
}

static void test_unconfirmed_send_completion_is_retained_under_backpressure(void)
{
    avic_bacnet_cov_transport_event_t event;

    avic_bacnet_cov_transport_reset();
    for (uint64_t i = 0; i < 128u; ++i) {
        assert(avic_bacnet_cov_transport_test_push_event(30000u + i));
    }

    /* The datalink has already accepted the unconfirmed notification. Its
     * completion must be retained, not converted into a retryable send error. */
    assert(avic_bacnet_cov_transport_test_retain_unconfirmed_completion(13001u));
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);

    assert(avic_bacnet_cov_transport_take_event(&event));
    avic_bacnet_cov_transport_tick();
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);

    for (size_t i = 0; i < 127u; ++i) {
        assert(avic_bacnet_cov_transport_take_event(&event));
    }
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 13001u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(!avic_bacnet_cov_transport_take_event(&event));
}

static void test_full_event_queue_does_not_drop_pending_completion(void)
{
    BACNET_ADDRESS destination = make_address(0xacU, 0x10u, 3001u);
    avic_bacnet_cov_transport_event_t event;

    avic_bacnet_cov_transport_reset();
    assert(avic_bacnet_cov_transport_test_track(&destination, 31u, 12345u));
    for (uint64_t i = 0; i < 128u; ++i) {
        assert(avic_bacnet_cov_transport_test_push_event(20000u + i));
    }
    avic_bacnet_cov_transport_simple_ack(&destination, 31u);
    assert(avic_bacnet_cov_transport_test_pending_count() == 1u);

    assert(avic_bacnet_cov_transport_take_event(&event));
    /* The ACK is delivered once. Queue capacity returning must flush the
     * retained completion from the timer pump; no duplicate ACK is expected. */
    avic_bacnet_cov_transport_tick();
    assert(avic_bacnet_cov_transport_test_pending_count() == 0u);

    for (size_t i = 0; i < 127u; ++i) {
        assert(avic_bacnet_cov_transport_take_event(&event));
    }
    assert(avic_bacnet_cov_transport_take_event(&event));
    assert(event.delivery_id == 12345u);
    assert(event.invoke_id == 31u);
    assert(event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE);
    assert(!avic_bacnet_cov_transport_take_event(&event));
}

int main(void)
{
    test_ack_requires_exact_source_and_invoke_id();
    test_routed_mstp_ack_matches_original_sadr_not_router_mac();
    test_routed_bacnet_ip_ack_matches_original_sadr_not_router_mac();
    test_routed_ack_rejects_direct_mac_alias();
    test_unqualified_ip_ack_requires_configured_ip_network();
    test_unqualified_ip_ack_matches_resolved_ingress_network();
    test_direct_peer_ack_matches_network_address_and_link_mac();
    test_failure_requires_exact_source_and_preserves_reason();
    test_error_reject_abort_and_timeout_reasons_are_preserved();
    test_terminal_ack_releases_owned_tsm_invoke_id();
    test_terminal_failure_releases_owned_tsm_invoke_id();
    test_unconfirmed_send_completion_is_retained_under_backpressure();
    test_full_event_queue_does_not_drop_pending_completion();
    test_owned_invoke_id_released_when_event_queue_is_full();
    puts("BACnet COV transport correlation tests: PASS");
    return 0;
}
