#ifndef AVIC_WORKER_UDS_CLIENT_H
#define AVIC_WORKER_UDS_CLIENT_H

#include <stddef.h>
#include <stdint.h>
#ifdef _WIN32
#include <windows.h>
typedef DWORD avic_worker_pid_t;
#else
#include <sys/types.h>
typedef pid_t avic_worker_pid_t;
#endif

typedef enum avic_worker_uds_status {
    AVIC_WORKER_UDS_OK = 0,
    AVIC_WORKER_UDS_NACK,
    AVIC_WORKER_UDS_INVALID_ARGUMENT,
    AVIC_WORKER_UDS_UNTRUSTED_SOCKET_PATH,
    AVIC_WORKER_UDS_SOCKET_ERROR,
    AVIC_WORKER_UDS_CONNECT_TIMEOUT,
    AVIC_WORKER_UDS_CONNECT_ERROR,
    AVIC_WORKER_UDS_PEER_IDENTITY_MISMATCH,
    AVIC_WORKER_UDS_IO_TIMEOUT,
    AVIC_WORKER_UDS_IO_ERROR,
    AVIC_WORKER_UDS_INVALID_REQUEST,
    AVIC_WORKER_UDS_INVALID_RESPONSE,
    AVIC_WORKER_UDS_RESPONSE_MISMATCH
} avic_worker_uds_status;

typedef struct avic_worker_uds_config {
    const char *socket_path;
    uint32_t connect_timeout_ms;
    uint32_t io_timeout_ms;
    avic_worker_pid_t expected_server_pid;
#ifdef _WIN32
    /* Exact TokenUser SID of the Runtime Host service account. */
    const char *expected_server_sid;
#else
    uid_t expected_server_uid;
    gid_t expected_server_gid;
#endif
} avic_worker_uds_config;

typedef avic_worker_uds_status (*avic_worker_telemetry_send_fn)(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    uint16_t *nack_code,
    void *context);

typedef struct avic_worker_retry_policy {
    uint32_t max_attempts;
    uint32_t initial_backoff_ms;
    uint32_t max_backoff_ms;
    uint32_t total_deadline_ms;
} avic_worker_retry_policy;

/*
 * Send exactly one TELEMETRY_BATCH frame and wait for its correlated ACK/NACK.
 * The caller owns and retains the immutable frame bytes for safe retry after
 * timeout; retries must resend the exact same sequence/correlation/payload.
 *
 * ACK means Host ingress admission only. It does not mean field I/O/readback.
 */
/* Synchronous single-request application RPC over the authenticated Worker channel.
 * The request must use an application request extension kind; the response
 * must use its matching response extension kind. No automatic retry is allowed
 * after an uncertain outcome; the application owns idempotency and replay policy. */
avic_worker_uds_status avic_worker_uds_exchange_rpc(
    const avic_worker_uds_config *config,
    const uint8_t *request_frame,
    size_t request_length,
    uint8_t *response_frame,
    size_t response_capacity,
    size_t *response_length);

avic_worker_uds_status avic_worker_uds_send_telemetry(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    uint16_t *nack_code);

/*
 * Bounded retry wrapper. Retries only transient transport errors and NACK
 * code 1 (ingress backpressure). Identity/protocol/payload NACKs fail closed.
 * The exact same immutable frame bytes are passed to every attempt.
 */
avic_worker_uds_status avic_worker_send_telemetry_with_retry(
    avic_worker_telemetry_send_fn send_fn,
    void *context,
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    const avic_worker_retry_policy *policy,
    uint16_t *nack_code);

avic_worker_uds_status avic_worker_uds_send_telemetry_with_retry(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    const avic_worker_retry_policy *policy,
    uint16_t *nack_code);

const char *avic_worker_uds_status_string(avic_worker_uds_status status);

#endif
