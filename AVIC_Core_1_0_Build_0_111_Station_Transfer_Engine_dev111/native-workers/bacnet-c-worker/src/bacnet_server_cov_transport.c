#include "bacnet_server_cov_transport.h"

#include <string.h>

#include "bacnet/apdu.h"
#include "bacnet/basic/service/h_apdu.h"
#include "bacnet/basic/tsm/tsm.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet_server_cov_apdu.h"

#define COV_TRANSPORT_MAX_TRACKED 128u

typedef struct {
    int active;
    uint8_t invoke_id;
    int owns_invoke_id;
    uint64_t delivery_id;
    BACNET_ADDRESS destination;
    int completion_pending;
    avic_bacnet_cov_transport_result_t completion_result;
    uint8_t completion_reason;
} pending_delivery_t;

static pending_delivery_t pending[COV_TRANSPORT_MAX_TRACKED];
static avic_bacnet_cov_transport_event_t events[COV_TRANSPORT_MAX_TRACKED];
static size_t event_head;
static size_t event_count;
static uint16_t default_ip_network_number;

int avic_bacnet_cov_transport_set_default_ip_network(uint16_t network_number)
{
    if (network_number > 65534u) return 0;
    default_ip_network_number = network_number;
    return 1;
}

static int direct_ip_network_matches(
    const BACNET_ADDRESS *left, const BACNET_ADDRESS *right)
{
    /* Plain IPv4 subscribers have net=0 in the Station lease. Resolve that
     * wildcard only to the exact configured IP uplink network. Never let a
     * matching IPv4+UDP tuple on another BACnet network settle this delivery. */
    if (left->net == right->net) {
        /* Network zero is an unresolved Station lease address, not a
         * globally valid BACnet network. Do not let two unqualified peers
         * correlate when this Worker has no configured IP uplink. */
        return left->net != 0u || default_ip_network_number != 0u;
    }
    if (left->net == 0u) {
        return default_ip_network_number != 0u
            && right->net == default_ip_network_number;
    }
    if (right->net == 0u) {
        return default_ip_network_number != 0u
            && left->net == default_ip_network_number;
    }
    return 0;
}

static int same_address(const BACNET_ADDRESS *left, const BACNET_ADDRESS *right)
{
    if (!left || !right || left->len > MAX_MAC_LEN || right->len > MAX_MAC_LEN ||
        left->mac_len > MAX_MAC_LEN || right->mac_len > MAX_MAC_LEN) {
        return 0;
    }

    /* Routed identities are SNET/SADR. They must match each other; a
     * previous-hop router MAC must never alias the remote device address. */
    if (left->len != 0u && right->len != 0u) {
        return left->net == right->net && left->len == right->len
            && memcmp(left->adr, right->adr, left->len) == 0;
    }

    /* A direct MS/TP subscriber is stored by the lease codec with its
     * network-qualified one-octet DADR (len=1). The receive-side Station
     * source has the ingress network plus only the link MAC (len=0).
     * Match that canonical direct-link form without weakening routed
     * SNET/SADR matching above. */
    if (left->net == right->net &&
        left->len == 1u && left->mac_len == 1u &&
        right->len == 0u && right->mac_len == 1u &&
        left->adr[0] == left->mac[0] &&
        left->mac[0] == right->mac[0]) {
        return 1;
    }
    if (right->net == left->net &&
        right->len == 1u && right->mac_len == 1u &&
        left->len == 0u && left->mac_len == 1u &&
        right->adr[0] == right->mac[0] &&
        right->mac[0] == left->mac[0]) {
        return 1;
    }

    /* BACnet/IP's direct six-octet address is represented in both adr[] and
     * mac[] on the resolved destination, while the receive-side datalink
     * source carries only mac[]. Permit this one canonical direct-IP shape. */
    if (direct_ip_network_matches(left, right) &&
        left->len == 6u && left->mac_len == 6u && right->len == 0u &&
        right->mac_len == 6u &&
        memcmp(left->adr, left->mac, 6u) == 0 &&
        memcmp(left->mac, right->mac, 6u) == 0) {
        return 1;
    }
    if (direct_ip_network_matches(left, right) &&
        right->len == 6u && right->mac_len == 6u && left->len == 0u &&
        left->mac_len == 6u &&
        memcmp(right->adr, right->mac, 6u) == 0 &&
        memcmp(right->mac, left->mac, 6u) == 0) {
        return 1;
    }

    /* Direct peers (including MS/TP) match on link MAC only when neither
     * address carries a routed SNET/SADR identity. */
    if (left->len == 0u && right->len == 0u &&
        left->mac_len == 6u && right->mac_len == 6u &&
        direct_ip_network_matches(left, right)) {
        return memcmp(left->mac, right->mac, left->mac_len) == 0;
    }
    return 0;
}

static size_t pending_count(void)
{
    size_t count = 0u;
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (pending[i].active) ++count;
    }
    return count;
}

static int push_event(uint64_t delivery_id, uint8_t invoke_id,
                      avic_bacnet_cov_transport_result_t result, uint8_t reason)
{
    if (event_count >= COV_TRANSPORT_MAX_TRACKED) return 0;
    size_t tail = (event_head + event_count) % COV_TRANSPORT_MAX_TRACKED;
    events[tail].delivery_id = delivery_id;
    events[tail].invoke_id = invoke_id;
    events[tail].result = result;
    events[tail].reason = reason;
    ++event_count;
    return 1;
}

static void queue_or_retain_completion(
    pending_delivery_t *delivery,
    avic_bacnet_cov_transport_result_t result,
    uint8_t reason)
{
    if (!delivery || !delivery->active) return;
    if (push_event(delivery->delivery_id, delivery->invoke_id, result, reason)) {
        memset(delivery, 0, sizeof(*delivery));
        return;
    }
    delivery->completion_pending = 1;
    delivery->completion_result = result;
    delivery->completion_reason = reason;
}

static pending_delivery_t *find_pending(
    const BACNET_ADDRESS *source, uint8_t invoke_id)
{
    if (!source || invoke_id == 0u) return NULL;
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (pending[i].active && pending[i].invoke_id == invoke_id &&
            same_address(&pending[i].destination, source)) {
            return &pending[i];
        }
    }
    return NULL;
}

static void finish_pending(
    pending_delivery_t *delivery,
    avic_bacnet_cov_transport_result_t result,
    uint8_t reason)
{
    if (!delivery || !delivery->active) return;
    /* Release the TSM transaction on every terminal APDU outcome. The
     * Station delivery may remain queued if its bounded event ring is full,
     * but the network invoke ID is no longer needed after ACK/Error/Reject/
     * Abort/timeout and must not leak until the worker is restarted. */
    if (delivery->owns_invoke_id) {
        if (!tsm_invoke_id_free(delivery->invoke_id)) {
            tsm_free_invoke_id(delivery->invoke_id);
        }
        delivery->owns_invoke_id = 0;
    }
    /* ACK/Error/Reject/Abort is a one-shot network event. Retain the
     * terminal result if the Station event ring is full. */
    queue_or_retain_completion(delivery, result, reason);
}

int avic_bacnet_cov_transport_send(
    const BACNET_ADDRESS *destination,
    BACNET_MESSAGE_PRIORITY priority,
    int confirmed,
    uint64_t delivery_id,
    const BACNET_COV_DATA *notification)
{
    uint8_t apdu[MAX_MPDU];
    BACNET_NPDU_DATA npdu_data = { 0 };
    int apdu_length;
    int bytes_sent;

    if (!destination || !notification || delivery_id == 0u ||
        (confirmed != 0 && confirmed != 1) ||
        destination->mac_len == 0u || destination->mac_len > MAX_MAC_LEN ||
        event_count + pending_count() >= COV_TRANSPORT_MAX_TRACKED) {
        return 0;
    }

    uint8_t invoke_id = 0u;
    pending_delivery_t *slot = NULL;
    /* Reserve a bounded completion slot for both confirmed and unconfirmed
     * notifications. A successful datalink send must never be reported as a
     * send failure merely because the Station event ring is temporarily full. */
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (!pending[i].active) {
            slot = &pending[i];
            break;
        }
    }
    if (!slot) return 0;
    if (confirmed) {
        invoke_id = tsm_next_free_invokeID();
        if (invoke_id == 0u) return 0;
    }

    if (confirmed) {
        apdu_length = avic_bacnet_cov_encode_notification(
            apdu, sizeof(apdu), 1, invoke_id, notification);
    } else {
        apdu_length = avic_bacnet_cov_encode_notification(
            apdu, sizeof(apdu), 0, 0u, notification);
    }
    if (apdu_length <= 0 || (size_t)apdu_length > sizeof(apdu)) {
        if (invoke_id != 0u) tsm_free_invoke_id(invoke_id);
        return 0;
    }

    /* TSM stores and retransmits this APDU with the same NPDU settings.
     * The Station datalink hook encodes it on initial send and on retry. */
    npdu_encode_npdu_data(&npdu_data, confirmed != 0, priority);

    if (confirmed) {
        slot->active = 1;
        slot->owns_invoke_id = 1;
        slot->invoke_id = invoke_id;
        slot->delivery_id = delivery_id;
        slot->destination = *destination;
        tsm_set_confirmed_unsegmented_transaction(
            invoke_id, destination, &npdu_data, apdu, (uint16_t)apdu_length);
    }

    bytes_sent = datalink_send_pdu(
        (BACNET_ADDRESS *)destination, &npdu_data, apdu,
        (uint16_t)apdu_length);
    if (bytes_sent <= 0) {
        if (confirmed) {
            memset(slot, 0, sizeof(*slot));
            tsm_free_invoke_id(invoke_id);
        }
        return 0;
    }

    if (!confirmed) {
        /* The datalink accepted the notification. If the event ring is full,
         * retain its completion in the reserved slot for the next transport
         * tick; returning failure here would cause a duplicate network send. */
        slot->active = 1;
        slot->owns_invoke_id = 0;
        slot->invoke_id = 0u;
        slot->delivery_id = delivery_id;
        slot->destination = *destination;
        queue_or_retain_completion(
            slot, AVIC_BACNET_COV_TRANSPORT_COMPLETE, 0u);
        return 1;
    }
    return 1;
}

void avic_bacnet_cov_transport_simple_ack(
    const BACNET_ADDRESS *source, uint8_t invoke_id)
{
    pending_delivery_t *delivery = find_pending(source, invoke_id);
    if (delivery) finish_pending(
        delivery, AVIC_BACNET_COV_TRANSPORT_COMPLETE, 0u);
}

void avic_bacnet_cov_transport_failure(
    const BACNET_ADDRESS *source, uint8_t invoke_id, uint8_t reason)
{
    pending_delivery_t *delivery = find_pending(source, invoke_id);
    if (delivery) finish_pending(
        delivery, AVIC_BACNET_COV_TRANSPORT_FAILED, reason);
}

void avic_bacnet_cov_transport_tick(void)
{
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (!pending[i].active) continue;

        if (pending[i].completion_pending) {
            if (push_event(pending[i].delivery_id, pending[i].invoke_id,
                    pending[i].completion_result, pending[i].completion_reason)) {
                memset(&pending[i], 0, sizeof(pending[i]));
            }
            continue;
        }

        if (tsm_invoke_id_failed(pending[i].invoke_id)) {
            finish_pending(&pending[i], AVIC_BACNET_COV_TRANSPORT_FAILED, 0xffu);
        }
    }
}

int avic_bacnet_cov_transport_take_event(
    avic_bacnet_cov_transport_event_t *event)
{
    if (!event || event_count == 0u) return 0;
    *event = events[event_head];
    memset(&events[event_head], 0, sizeof(events[event_head]));
    event_head = (event_head + 1u) % COV_TRANSPORT_MAX_TRACKED;
    --event_count;
    return 1;
}


#ifdef AVIC_BACNET_COV_TRANSPORT_TESTING
int avic_bacnet_cov_transport_test_track(
    const BACNET_ADDRESS *destination, uint8_t invoke_id, uint64_t delivery_id)
{
    if (!destination || invoke_id == 0u || delivery_id == 0u ||
        event_count + pending_count() >= COV_TRANSPORT_MAX_TRACKED) {
        return 0;
    }
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (!pending[i].active) {
            pending[i].active = 1;
            pending[i].owns_invoke_id = 0;
            pending[i].invoke_id = invoke_id;
            pending[i].delivery_id = delivery_id;
            pending[i].destination = *destination;
            return 1;
        }
    }
    return 0;
}

int avic_bacnet_cov_transport_test_track_owned(
    const BACNET_ADDRESS *destination, uint64_t delivery_id, uint8_t *invoke_id)
{
    if (!destination || !invoke_id || delivery_id == 0u ||
        event_count + pending_count() >= COV_TRANSPORT_MAX_TRACKED) {
        return 0;
    }
    uint8_t allocated = tsm_next_free_invokeID();
    if (allocated == 0u) return 0;
    BACNET_NPDU_DATA npdu_data = { 0 };
    const uint8_t test_apdu[] = { 0x00u, 0x00u };
    tsm_set_confirmed_unsegmented_transaction(
        allocated, destination, &npdu_data, test_apdu, sizeof(test_apdu));
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (!pending[i].active) {
            pending[i].active = 1;
            pending[i].owns_invoke_id = 1;
            pending[i].invoke_id = allocated;
            pending[i].delivery_id = delivery_id;
            pending[i].destination = *destination;
            *invoke_id = allocated;
            return 1;
        }
    }
    tsm_free_invoke_id(allocated);
    return 0;
}

int avic_bacnet_cov_transport_test_push_event(uint64_t delivery_id)
{
    return push_event(delivery_id, 0u, AVIC_BACNET_COV_TRANSPORT_COMPLETE, 0u);
}

int avic_bacnet_cov_transport_test_retain_unconfirmed_completion(
    uint64_t delivery_id)
{
    /* Simulate a datalink-accepted send whose completion arrives after the
     * event ring filled. The reserved pending slot is independent of ring
     * occupancy; production send() still reserves capacity before transmission. */
    if (delivery_id == 0u ||
        pending_count() >= COV_TRANSPORT_MAX_TRACKED) {
        return 0;
    }
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (!pending[i].active) {
            pending[i].active = 1;
            pending[i].delivery_id = delivery_id;
            queue_or_retain_completion(
                &pending[i], AVIC_BACNET_COV_TRANSPORT_COMPLETE, 0u);
            return 1;
        }
    }
    return 0;
}

size_t avic_bacnet_cov_transport_test_pending_count(void)
{
    return pending_count();
}
#endif

void avic_bacnet_cov_transport_reset(void)
{
    for (size_t i = 0; i < COV_TRANSPORT_MAX_TRACKED; ++i) {
        if (pending[i].active && pending[i].owns_invoke_id &&
            !tsm_invoke_id_free(pending[i].invoke_id)) {
            tsm_free_invoke_id(pending[i].invoke_id);
        }
    }
    memset(pending, 0, sizeof(pending));
    memset(events, 0, sizeof(events));
    event_head = 0u;
    event_count = 0u;
    default_ip_network_number = 0u;
}
