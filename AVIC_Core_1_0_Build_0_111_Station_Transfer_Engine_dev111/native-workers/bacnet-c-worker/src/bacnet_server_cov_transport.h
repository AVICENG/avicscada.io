#ifndef AVIC_BACNET_SERVER_COV_TRANSPORT_H
#define AVIC_BACNET_SERVER_COV_TRANSPORT_H

#include <stdint.h>
#include <stddef.h>

#include "bacnet/cov.h"
#include "bacnet/npdu.h"

typedef enum {
    AVIC_BACNET_COV_TRANSPORT_COMPLETE = 1,
    AVIC_BACNET_COV_TRANSPORT_FAILED = 2
} avic_bacnet_cov_transport_result_t;

typedef struct {
    uint64_t delivery_id;
    uint8_t invoke_id;
    avic_bacnet_cov_transport_result_t result;
    uint8_t reason;
} avic_bacnet_cov_transport_event_t;

/* Send one Station-leased COV candidate to its exact BACnet/IP subscriber.
 * Unconfirmed delivery completes only after datalink_send_pdu succeeds.
 * Confirmed delivery remains pending until matching SimpleACK or failure. */
int avic_bacnet_cov_transport_send(
    const BACNET_ADDRESS *destination,
    BACNET_MESSAGE_PRIORITY priority,
    int confirmed,
    uint64_t delivery_id,
    const BACNET_COV_DATA *notification);

/* Resolve unqualified IPv4 subscribers against the one configured BACnet/IP port.
 * Zero disables unqualified-IP matching (e.g. MS/TP-only Workers). */
int avic_bacnet_cov_transport_set_default_ip_network(uint16_t network_number);

/* Called from the BACnet Stack's SimpleACK/Error/Reject/Abort handlers. */
void avic_bacnet_cov_transport_simple_ack(
    const BACNET_ADDRESS *source, uint8_t invoke_id);
void avic_bacnet_cov_transport_failure(
    const BACNET_ADDRESS *source, uint8_t invoke_id, uint8_t reason);

/* Run after TSM timers advance; converts timed-out confirmed sends to failures. */
void avic_bacnet_cov_transport_tick(void);

/* Drain one completion/failure for the Station RPC adapter. Returns 1 if present. */
int avic_bacnet_cov_transport_take_event(
    avic_bacnet_cov_transport_event_t *event);

void avic_bacnet_cov_transport_reset(void);

#endif

#ifdef AVIC_BACNET_COV_TRANSPORT_TESTING
int avic_bacnet_cov_transport_test_track(
    const BACNET_ADDRESS *destination, uint8_t invoke_id, uint64_t delivery_id);
int avic_bacnet_cov_transport_test_track_owned(
    const BACNET_ADDRESS *destination, uint64_t delivery_id, uint8_t *invoke_id);
int avic_bacnet_cov_transport_test_push_event(uint64_t delivery_id);
size_t avic_bacnet_cov_transport_test_pending_count(void);
int avic_bacnet_cov_transport_test_retain_unconfirmed_completion(
    uint64_t delivery_id);
#endif
