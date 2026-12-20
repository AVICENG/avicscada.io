#include "bacnet_server_cov_worker.h"

#include <string.h>

#include <jansson.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#else
#endif

#include "bacnet/bacdef.h"
#include "bacnet/bacstr.h"
#include "bacnet/cov.h"
#include "bacnet_server_cov_transport.h"
#include "bacnet_server_cov_value_codec.h"
#include "bacnet_server_cov_lease_codec.h"

#define COV_WORKER_LEASE_MS 15000u
#define COV_WORKER_POLL_INTERVAL_MS 50u

static uint64_t last_claim_ms;
static int claim_clock_started;
static avic_bacnet_cov_transport_event_t pending_settlement;
static int has_pending_settlement;


static void settle_events(avic_bacnet_telemetry_publisher *publisher)
{
    while (publisher) {
        if (!has_pending_settlement) {
            if (!avic_bacnet_cov_transport_take_event(&pending_settlement))
                return;
            has_pending_settlement = 1;
        }

        json_t *response = NULL;
        const char *action =
            pending_settlement.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE
                ? "complete" : "fail";
        int status = avic_bacnet_cov_delivery_rpc(
            publisher, action, 0u, pending_settlement.delivery_id, &response);
        if (response) json_decref(response);
        if (status != 1) {
            /* Keep the completion event until Station confirms the RPC. If
             * the Worker channel is down, lease expiry remains the fallback. */
            return;
        }
        memset(&pending_settlement, 0, sizeof(pending_settlement));
        has_pending_settlement = 0;
    }
}

int avic_bacnet_cov_worker_pump(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t local_device_instance,
    uint64_t now_monotonic_ms)
{
    if (!publisher || local_device_instance > BACNET_MAX_INSTANCE) return 0;
    settle_events(publisher);
    if (claim_clock_started && now_monotonic_ms >= last_claim_ms
        && now_monotonic_ms - last_claim_ms < COV_WORKER_POLL_INTERVAL_MS)
        return 1;
    claim_clock_started = 1;
    last_claim_ms = now_monotonic_ms;

    json_t *response = NULL;
    int status = avic_bacnet_cov_delivery_rpc(
        publisher, "claim", COV_WORKER_LEASE_MS, 0u, &response);
    if (status != 1 || !response) {
        if (response) json_decref(response);
        /* A transient Station-channel failure must not terminate the BACnet
         * protocol Worker. The Station lease expires and becomes retryable. */
        return 1;
    }
    json_t *lease = json_object_get(response, "lease");
    if (json_is_null(lease)) {
        json_decref(response);
        return 1;
    }
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0u;
    int valid = json_is_object(lease)
        && avic_bacnet_cov_decode_lease(
            lease, local_device_instance, &destination, &notification,
            &property_value, &confirmed, &delivery_id);
    int sent = valid && avic_bacnet_cov_transport_send(
        &destination, MESSAGE_PRIORITY_NORMAL, confirmed,
        delivery_id, &notification);
    json_decref(response);

    if (!sent) {
        json_t *failed = NULL;
        if (delivery_id != 0u
            && avic_bacnet_cov_delivery_rpc(
                publisher, "fail", 0u, delivery_id, &failed) == 1
            && failed) json_decref(failed);
    }
    return 1;
}

void avic_bacnet_cov_worker_reset(void)
{
    last_claim_ms = 0u;
    claim_clock_started = 0;
    memset(&pending_settlement, 0, sizeof(pending_settlement));
    has_pending_settlement = 0;
}
