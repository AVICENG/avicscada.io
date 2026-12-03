#ifndef AVIC_MSTP_WORKER_SESSION_H
#define AVIC_MSTP_WORKER_SESSION_H

#include "mstp_config.h"
#include "mstp_event_loop.h"
#include "mstp_serial_hal.h"

#include <stdbool.h>
#include <stdint.h>

typedef enum avic_mstp_session_state {
    AVIC_MSTP_SESSION_NEW = 0,
    AVIC_MSTP_SESSION_INITIALIZED,
    AVIC_MSTP_SESSION_CONFIGURED,
    AVIC_MSTP_SESSION_READY,
    AVIC_MSTP_SESSION_STOPPING,
    AVIC_MSTP_SESSION_WAIT_SUPERVISOR_EOF,
    AVIC_MSTP_SESSION_STOPPED,
    AVIC_MSTP_SESSION_FAILED
} avic_mstp_session_state;

typedef enum avic_mstp_session_status {
    AVIC_MSTP_SESSION_OK = 0,
    AVIC_MSTP_SESSION_INVALID_ARGUMENT,
    AVIC_MSTP_SESSION_STALE_GENERATION,
    AVIC_MSTP_SESSION_INVALID_TRANSITION,
    AVIC_MSTP_SESSION_CONFIG_REJECTED,
    AVIC_MSTP_SESSION_SERIAL_ADOPTION_FAILED,
    AVIC_MSTP_SESSION_EVENT_LOOP_FAILED,
    AVIC_MSTP_SESSION_INVALID_STOP_ATTEMPT
} avic_mstp_session_status;

typedef struct avic_mstp_worker_session {
    avic_mstp_session_state state;
    uint64_t generation;
    avic_mstp_config config;
    avic_mstp_serial serial;
    avic_mstp_event_loop loop;
    bool serial_adopted;
    bool loop_initialized;
} avic_mstp_worker_session;

/* initialize is accepted only once and binds this process to one generation. */
avic_mstp_session_status avic_mstp_worker_initialize(
    avic_mstp_worker_session *session, uint64_t generation);

/* configure validates the complete UART profile and adopts only the inherited endpoint. */
avic_mstp_session_status avic_mstp_worker_configure(
    avic_mstp_worker_session *session, uint64_t generation,
    const avic_mstp_config *config, uint32_t inter_octet_timeout_ms,
    uint32_t tx_timeout_ms, avic_mstp_loop_frame_callback on_frame,
    void *callback_context);

/* start moves to READY only after HAL and RX/FSM/TX loop initialization succeed. */
avic_mstp_session_status avic_mstp_worker_start(
    avic_mstp_worker_session *session, uint64_t generation);

/* Called after the event loop is quiescent; closes only the Worker handle copy. */
/* Success enters STOPPING; STOPPED is forbidden until Supervisor EOF. */
avic_mstp_session_status avic_mstp_worker_stop_prepare(
    avic_mstp_worker_session *session, uint64_t generation,
    const char *lifecycle_attempt_id);

/* Call only after the complete stop_ack frame was written successfully. */
avic_mstp_session_status avic_mstp_worker_stop_ack_sent(
    avic_mstp_worker_session *session, uint64_t generation);

/* Call only after clean EOF on Supervisor->Worker IPC (frame boundary). */
avic_mstp_session_status avic_mstp_worker_supervisor_eof(
    avic_mstp_worker_session *session, uint64_t generation);

/* A WAIT_SUPERVISOR_EOF deadline expiry is terminal and must fail closed. */
avic_mstp_session_status avic_mstp_worker_supervisor_eof_timeout(
    avic_mstp_worker_session *session, uint64_t generation);

/* Compatibility alias: prepares STOP but does not claim process completion. */
avic_mstp_session_status avic_mstp_worker_stop(
    avic_mstp_worker_session *session, uint64_t generation,
    const char *lifecycle_attempt_id);

/* Every runtime operation is fenced by the immutable process generation. */
avic_mstp_event_loop_status avic_mstp_worker_step(
    avic_mstp_worker_session *session, uint64_t generation,
    uint32_t wait_ms);


#endif
