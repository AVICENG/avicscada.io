#include "bacnet_server_cov_worker.h"

#include "bacnet_server_cov_transport.h"
#include "telemetry_publisher.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    const char *actions[8];
    unsigned calls;
    const char *fail_action_once;
    unsigned failed_once;
} rpc_script_t;

static rpc_script_t script;
static int malformed_claim_once;

int avic_bacnet_cov_delivery_rpc(
    avic_bacnet_telemetry_publisher *publisher,
    const char *action,
    uint64_t lease_ms,
    uint64_t delivery_id,
    json_t **response)
{
    (void)publisher;
    assert(action != NULL);
    assert(response != NULL);
    assert(script.calls < sizeof(script.actions) / sizeof(script.actions[0]));
    script.actions[script.calls++] = action;

    if (script.fail_action_once != NULL &&
        strcmp(action, script.fail_action_once) == 0 &&
        script.failed_once == 0u) {
        script.failed_once = 1u;
        *response = NULL;
        return 0;
    }

    if (strcmp(action, "claim") == 0) {
        assert(lease_ms == 15000u);
        assert(delivery_id == 0u);
        if (malformed_claim_once) {
            malformed_claim_once = 0;
            json_t *lease = json_pack("{s:I}", "delivery_id", 7003);
            *response = lease != NULL
                ? json_pack("{s:O}", "lease", lease) : NULL;
        } else {
            *response = json_pack("{s:O}", "lease", json_null());
        }
        return *response != NULL ? 1 : 0;
    }

    if (strcmp(action, "complete") == 0 || strcmp(action, "fail") == 0) {
        assert(lease_ms == 0u);
        assert(delivery_id != 0u);
        *response = json_object();
        return *response != NULL ? 1 : 0;
    }

    return 0;
}

static avic_bacnet_telemetry_publisher *fake_publisher(void)
{
    return (avic_bacnet_telemetry_publisher *)(uintptr_t)1u;
}

static BACNET_ADDRESS make_subscriber(void)
{
    BACNET_ADDRESS address;
    memset(&address, 0, sizeof(address));
    address.mac_len = 6u;
    address.mac[0] = 192u;
    address.mac[1] = 0u;
    address.mac[2] = 2u;
    address.mac[3] = 44u;
    address.mac[4] = 0xbau;
    address.mac[5] = 0xc0u;
    return address;
}

static void reset_test(const char *fail_action_once)
{
    memset(&script, 0, sizeof(script));
    script.fail_action_once = fail_action_once;
    malformed_claim_once = 0;
    avic_bacnet_cov_worker_reset();
    avic_bacnet_cov_transport_reset();
    /* The fixture models an unqualified IPv4 Station lease. Production
     * Worker startup resolves it against the configured BACnet/IP network. */
    assert(avic_bacnet_cov_transport_set_default_ip_network(3001u));
}

static void test_complete_settlement_retries_before_next_claim(void)
{
    BACNET_ADDRESS subscriber = make_subscriber();
    reset_test("complete");
    assert(avic_bacnet_cov_transport_test_track(&subscriber, 17u, 7001u));
    avic_bacnet_cov_transport_simple_ack(&subscriber, 17u);

    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 100u) == 1);
    assert(script.calls == 1u);
    assert(strcmp(script.actions[0], "complete") == 0);

    /* A transient Station RPC failure must retain the terminal event and
     * must not claim another delivery until the retry is acknowledged. */
    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 101u) == 1);
    assert(script.calls == 3u);
    assert(strcmp(script.actions[1], "complete") == 0);
    assert(strcmp(script.actions[2], "claim") == 0);
}

static void test_failed_settlement_retries_before_next_claim(void)
{
    BACNET_ADDRESS subscriber = make_subscriber();
    reset_test("fail");
    assert(avic_bacnet_cov_transport_test_track(&subscriber, 18u, 7002u));
    avic_bacnet_cov_transport_failure(&subscriber, 18u, 0x05u);

    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 200u) == 1);
    assert(script.calls == 1u);
    assert(strcmp(script.actions[0], "fail") == 0);

    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 201u) == 1);
    assert(script.calls == 3u);
    assert(strcmp(script.actions[1], "fail") == 0);
    assert(strcmp(script.actions[2], "claim") == 0);
}

static void test_malformed_claim_keeps_delivery_id_for_retryable_failure(void)
{
    reset_test("fail");
    malformed_claim_once = 1;

    /* The lease codec extracts the Station-issued delivery ID before
     * validating the candidate payload. A malformed candidate therefore
     * becomes a retryable fail settlement instead of an orphaned lease. */
    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 300u) == 1);
    assert(script.calls == 1u);
    assert(strcmp(script.actions[0], "claim") == 0);

    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 301u) == 1);
    assert(script.calls == 2u);
    assert(strcmp(script.actions[1], "fail") == 0);

    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 302u) == 1);
    assert(script.calls == 3u);
    assert(strcmp(script.actions[2], "fail") == 0);

    /* The failed settlement is acknowledged before the poll interval allows
     * another claim; the following claim sees no lease. */
    assert(avic_bacnet_cov_worker_pump(fake_publisher(), 1234u, 350u) == 1);
    assert(script.calls == 4u);
    assert(strcmp(script.actions[3], "claim") == 0);
}

int main(void)
{
    test_complete_settlement_retries_before_next_claim();
    test_failed_settlement_retries_before_next_claim();
    test_malformed_claim_keeps_delivery_id_for_retryable_failure();
    avic_bacnet_cov_worker_reset();
    avic_bacnet_cov_transport_reset();
    puts("BACnet COV Worker settlement retry tests passed");
    return 0;
}
