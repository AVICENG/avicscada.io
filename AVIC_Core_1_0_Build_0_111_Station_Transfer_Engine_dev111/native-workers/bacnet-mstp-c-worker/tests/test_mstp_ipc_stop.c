#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_ipc_stop.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

#define WORKER_ID "11111111-1111-4111-8111-111111111111"
#define STOP_ID "22222222-2222-4222-8222-222222222222"
#define ATTEMPT_ID "33333333-3333-4333-8333-333333333333"

static json_t *make_envelope(const char *kind, const char *message_id,
                             json_int_t generation, json_int_t sequence,
                             json_t *payload)
{
    return json_pack("{s:s,s:i,s:s,s:s,s:s,s:s,s:s,s:s,s:s,s:I,s:I,s:s,s:o,s:o}",
        "contract", "avic.driver.ipc", "version", 1,
        "message_id", message_id, "kind", kind,
        "installation_id", "install-a", "project_id", "project-a",
        "station_id", "station-a", "driver_instance_id", "driver-a",
        "worker_id", WORKER_ID, "generation", generation,
        "sequence", sequence, "sent_at", "2026-12-03T08:00:00.000Z",
        "correlation_id", json_null(), "payload", payload);
}

static void test_valid_stop_ack_exact_contract(void)
{
    avic_mstp_ipc_context context = {0};
    json_t *initialize = make_envelope("initialize",
        "44444444-4444-4444-8444-444444444444", 42, 1, json_object());
    json_t *stop = make_envelope("stop", STOP_ID, 42, 2,
        json_pack("{s:i,s:s}", "stop_version", 1,
                  "lifecycle_attempt_id", ATTEMPT_ID));
    json_t *ack;
    json_t *payload;
    assert(avic_mstp_ipc_accept_initialize(&context, initialize) == AVIC_MSTP_IPC_OK);
    assert(avic_mstp_ipc_accept_stop(&context, stop) == AVIC_MSTP_IPC_OK);
    ack = avic_mstp_ipc_build_stop_ack(&context, "2026-12-03T08:00:01.000Z");
    assert(ack != NULL);
    assert(strcmp(json_string_value(json_object_get(ack, "kind")), "stop_ack") == 0);
    assert(strcmp(json_string_value(json_object_get(ack, "correlation_id")), STOP_ID) == 0);
    assert(json_integer_value(json_object_get(ack, "generation")) == 42);
    assert(json_integer_value(json_object_get(ack, "sequence")) == 1);
    payload = json_object_get(ack, "payload");
    assert(json_object_size(payload) == 2);
    assert(json_integer_value(json_object_get(payload, "stop_version")) == 1);
    assert(strcmp(json_string_value(json_object_get(payload, "lifecycle_attempt_id")),
                  ATTEMPT_ID) == 0);
    assert(strcmp(json_string_value(json_object_get(ack, "worker_id")), WORKER_ID) == 0);
    json_decref(ack);
    json_decref(stop);
    json_decref(initialize);
}

static void test_rejects_stale_generation_scope_and_unknown_payload(void)
{
    avic_mstp_ipc_context context = {0};
    json_t *initialize = make_envelope("initialize",
        "44444444-4444-4444-8444-444444444444", 42, 1, json_object());
    json_t *stop = make_envelope("stop", STOP_ID, 41, 2,
        json_pack("{s:i,s:s}", "stop_version", 1,
                  "lifecycle_attempt_id", ATTEMPT_ID));
    assert(avic_mstp_ipc_accept_initialize(&context, initialize) == AVIC_MSTP_IPC_OK);
    assert(avic_mstp_ipc_accept_stop(&context, stop) == AVIC_MSTP_IPC_GENERATION_MISMATCH);
    json_decref(stop);
    stop = make_envelope("stop", STOP_ID, 42, 2,
        json_pack("{s:i,s:s,s:b}", "stop_version", 1,
                  "lifecycle_attempt_id", ATTEMPT_ID, "unexpected", 1));
    assert(avic_mstp_ipc_accept_stop(&context, stop) == AVIC_MSTP_IPC_INVALID_STOP_PAYLOAD);
    json_decref(stop);
    stop = make_envelope("stop", STOP_ID, 42, 2,
        json_pack("{s:i,s:s}", "stop_version", 1,
                  "lifecycle_attempt_id", ATTEMPT_ID));
    json_object_set_new(stop, "worker_id",
        json_string("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"));
    assert(avic_mstp_ipc_accept_stop(&context, stop) == AVIC_MSTP_IPC_SCOPE_MISMATCH);
    json_decref(stop);
    json_decref(initialize);
}

static void test_rejects_duplicate_sequence_and_repeated_stop(void)
{
    avic_mstp_ipc_context context = {0};
    json_t *initialize = make_envelope("initialize",
        "44444444-4444-4444-8444-444444444444", 42, 1, json_object());
    json_t *stop = make_envelope("stop", STOP_ID, 42, 2,
        json_pack("{s:i,s:s}", "stop_version", 1,
                  "lifecycle_attempt_id", ATTEMPT_ID));
    assert(avic_mstp_ipc_accept_initialize(&context, initialize) == AVIC_MSTP_IPC_OK);
    assert(avic_mstp_ipc_accept_stop(&context, stop) == AVIC_MSTP_IPC_OK);
    assert(avic_mstp_ipc_accept_stop(&context, stop) == AVIC_MSTP_IPC_INVALID_STATE);
    json_decref(stop);
    json_decref(initialize);
}

int main(void)
{
    test_valid_stop_ack_exact_contract();
    test_rejects_stale_generation_scope_and_unknown_payload();
    test_rejects_duplicate_sequence_and_repeated_stop();
    puts("BACnet MS/TP strict STOP v1 IPC contract tests passed");
    return 0;
}
