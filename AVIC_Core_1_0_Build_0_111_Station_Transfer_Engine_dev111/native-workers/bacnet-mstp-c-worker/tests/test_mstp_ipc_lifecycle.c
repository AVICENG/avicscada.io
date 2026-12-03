#ifndef _WIN32
#define _POSIX_C_SOURCE 200809L
#endif
#include "mstp_ipc_stop.h"
#include "mstp_worker_session.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char *const SCOPE_FIELDS =
    "\"installation_id\":\"install-a\","
    "\"project_id\":\"project-a\","
    "\"station_id\":\"station-a\","
    "\"driver_instance_id\":\"driver-a\","
    "\"worker_id\":\"11111111-1111-4111-8111-111111111111\"";

static avic_mstp_ipc_context initialized_context(void)
{
    avic_mstp_ipc_context context;
    memset(&context, 0, sizeof(context));
    strcpy(context.scope.installation_id, "install-a");
    strcpy(context.scope.project_id, "project-a");
    strcpy(context.scope.station_id, "station-a");
    strcpy(context.scope.driver_instance_id, "driver-a");
    strcpy(context.scope.worker_id, "11111111-1111-4111-8111-111111111111");
    context.generation = 42u;
    context.incoming_sequence = 1u;
    context.initialized = 1;
    return context;
}

static json_t *configure_envelope(const char *scope, const char *payload,
                                  unsigned sequence)
{
    char buffer[2048];
    int written = snprintf(buffer, sizeof(buffer),
        "{\"contract\":\"avic.driver.ipc\",\"version\":1,"
        "\"message_id\":\"22222222-2222-4222-8222-222222222222\","
        "\"kind\":\"configure\",%s,\"generation\":42,\"sequence\":%u,"
        "\"sent_at\":\"2026-12-03T08:00:00.000Z\","
        "\"correlation_id\":null,\"payload\":%s}",
        scope, sequence, payload);
    assert(written > 0 && (size_t)written < sizeof(buffer));
    return json_loads(buffer, JSON_REJECT_DUPLICATES, NULL);
}

static json_t *start_envelope(unsigned sequence)
{
    char buffer[1024];
    int written = snprintf(buffer, sizeof(buffer),
        "{\"contract\":\"avic.driver.ipc\",\"version\":1,"
        "\"message_id\":\"33333333-3333-4333-8333-333333333333\","
        "\"kind\":\"start\",%s,\"generation\":42,\"sequence\":%u,"
        "\"sent_at\":\"2026-12-03T08:00:01.000Z\","
        "\"correlation_id\":null,\"payload\":{}}",
        SCOPE_FIELDS, sequence);
    assert(written > 0 && (size_t)written < sizeof(buffer));
    return json_loads(buffer, JSON_REJECT_DUPLICATES, NULL);
}

static const char *const VALID_CONFIG =
    "{\"protocol\":\"bacnet-mstp\",\"baud_rate\":38400,"
    "\"node_role\":\"master\",\"station_mac\":1,\"remote_station_mac\":2,"
    "\"max_master\":127,\"max_info_frames\":1,\"data_bits\":8,"
    "\"stop_bits\":1,\"parity\":\"N\",\"direction_control\":\"none\","
    "\"inter_octet_timeout_ms\":20,\"tx_timeout_ms\":100}";

static json_t *initialize_envelope(void)
{
    char buffer[1024];
    int written = snprintf(buffer, sizeof(buffer),
        "{\"contract\":\"avic.driver.ipc\",\"version\":1,"
        "\"message_id\":\"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa\","
        "\"kind\":\"initialize\",%s,\"generation\":42,\"sequence\":1,"
        "\"sent_at\":\"2026-12-03T07:59:59.000Z\","
        "\"correlation_id\":null,\"payload\":{}}", SCOPE_FIELDS);
    assert(written > 0 && (size_t)written < sizeof(buffer));
    return json_loads(buffer, JSON_REJECT_DUPLICATES, NULL);
}

static void test_initialize_and_correlated_responses(void)
{
    avic_mstp_ipc_context context;
    json_t *initialize = initialize_envelope();
    json_t *payload = json_pack("{s:s,s:s,s:s,s:[s]}",
        "driver_id", "bacnet-mstp", "package_version", "0.1.0-dev",
        "ipc_contract_version", "1.0", "capabilities", "diagnostics.read");
    json_t *response;
    assert(initialize != NULL && payload != NULL);
    memset(&context, 0, sizeof(context));
    assert(avic_mstp_ipc_accept_initialize(&context, initialize) == AVIC_MSTP_IPC_OK);
    response = avic_mstp_ipc_build_response(&context, initialize, "ready",
        payload, "2026-12-03T08:00:00.000Z");
    assert(response != NULL);
    assert(strcmp(json_string_value(json_object_get(response, "kind")), "ready") == 0);
    assert(json_integer_value(json_object_get(response, "sequence")) == 1);
    assert(strcmp(json_string_value(json_object_get(response, "correlation_id")),
        "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa") == 0);
    assert(context.outgoing_sequence == 1u);
    json_decref(response);
    json_decref(payload);
    json_decref(initialize);
}

static void test_initialize_configure_start_sequence(void)
{
    avic_mstp_ipc_context context;
    avic_mstp_config config;
    uint32_t inter_octet = 0u, tx_timeout = 0u;
    json_t *initialize = initialize_envelope();
    json_t *configure = configure_envelope(SCOPE_FIELDS, VALID_CONFIG, 2u);
    json_t *start = start_envelope(3u);
    memset(&context, 0, sizeof(context));
    assert(initialize != NULL && configure != NULL && start != NULL);
    assert(avic_mstp_ipc_accept_initialize(&context, initialize) == AVIC_MSTP_IPC_OK);
    assert(avic_mstp_ipc_accept_configure(&context, configure, &config,
        &inter_octet, &tx_timeout) == AVIC_MSTP_IPC_OK);
    assert(context.incoming_sequence == 2u);
    assert(config.baud_rate == 38400u);
    assert(config.node_role == AVIC_MSTP_NODE_MASTER);
    assert(config.data_bits == 8u && config.stop_bits == 1u && config.parity == 'N');
    assert(inter_octet == 20u && tx_timeout == 100u);
    assert(avic_mstp_ipc_accept_start(&context, start) == AVIC_MSTP_IPC_OK);
    assert(context.incoming_sequence == 3u);
    json_decref(initialize);
    json_decref(configure);
    json_decref(start);
}

static void test_invalid_inherited_serial_endpoint_fails_configure(void)
{
    avic_mstp_worker_session session;
    avic_mstp_config config;
    uint32_t inter_octet = 0u, tx_timeout = 0u;
    avic_mstp_ipc_context context = initialized_context();
    json_t *configure = configure_envelope(SCOPE_FIELDS, VALID_CONFIG, 2u);
    assert(configure != NULL);
    assert(avic_mstp_ipc_accept_configure(&context, configure, &config,
        &inter_octet, &tx_timeout) == AVIC_MSTP_IPC_OK);
#ifdef _WIN32
    assert(_putenv_s("AVIC_WORKER_SERIAL_HANDLE", "0") == 0);
#else
    assert(setenv("AVIC_WORKER_SERIAL_FD", "-1", 1) == 0);
#endif
    memset(&session, 0, sizeof(session));
    assert(avic_mstp_worker_initialize(&session, 42u) == AVIC_MSTP_SESSION_OK);
    assert(avic_mstp_worker_configure(&session, 42u, &config,
        inter_octet, tx_timeout, NULL, NULL) ==
        AVIC_MSTP_SESSION_SERIAL_ADOPTION_FAILED);
#ifdef _WIN32
    assert(_putenv_s("AVIC_WORKER_SERIAL_HANDLE", "") == 0);
#else
    assert(unsetenv("AVIC_WORKER_SERIAL_FD") == 0);
#endif
    json_decref(configure);
}

static void test_start_before_configure_is_rejected(void)
{
    avic_mstp_ipc_context context = initialized_context();
    json_t *start = start_envelope(3u);
    assert(start != NULL);
    assert(avic_mstp_ipc_accept_start(&context, start) ==
        AVIC_MSTP_IPC_INVALID_ENVELOPE);
    assert(context.incoming_sequence == 1u);
    json_decref(start);
}

static void test_wrong_scope_and_non_8n1_are_rejected_without_sequence_commit(void)
{
    avic_mstp_ipc_context context = initialized_context();
    avic_mstp_config config;
    uint32_t inter_octet = 0u, tx_timeout = 0u;
    const char *wrong_scope =
        "\"installation_id\":\"install-b\","
        "\"project_id\":\"project-a\",\"station_id\":\"station-a\","
        "\"driver_instance_id\":\"driver-a\","
        "\"worker_id\":\"11111111-1111-4111-8111-111111111111\"";
    json_t *wrong = configure_envelope(wrong_scope, VALID_CONFIG, 2u);
    assert(wrong != NULL);
    assert(avic_mstp_ipc_accept_configure(&context, wrong, &config,
        &inter_octet, &tx_timeout) == AVIC_MSTP_IPC_INVALID_ENVELOPE);
    assert(context.incoming_sequence == 1u);
    json_decref(wrong);

    const char *bad_config =
        "{\"protocol\":\"bacnet-mstp\",\"baud_rate\":38400,"
        "\"node_role\":\"master\",\"station_mac\":1,\"remote_station_mac\":2,"
        "\"max_master\":127,\"max_info_frames\":1,\"data_bits\":7,"
        "\"stop_bits\":1,\"parity\":\"N\",\"direction_control\":\"none\","
        "\"inter_octet_timeout_ms\":20,\"tx_timeout_ms\":100}";
    json_t *bad = configure_envelope(SCOPE_FIELDS, bad_config, 2u);
    assert(bad != NULL);
    assert(avic_mstp_ipc_accept_configure(&context, bad, &config,
        &inter_octet, &tx_timeout) == AVIC_MSTP_IPC_INVALID_CONFIGURATION);
    assert(context.incoming_sequence == 1u);
    json_decref(bad);
}

int main(void)
{
    test_initialize_and_correlated_responses();
    test_initialize_configure_start_sequence();
    test_invalid_inherited_serial_endpoint_fails_configure();
    test_start_before_configure_is_rejected();
    test_wrong_scope_and_non_8n1_are_rejected_without_sequence_commit();
    puts("MS/TP IPC lifecycle tests passed");
    return 0;
}
