#include "mstp_worker_session.h"

#include <errno.h>
#include <string.h>

static const char *rts_name(avic_mstp_direction_control direction)
{
    switch (direction) {
    case AVIC_MSTP_DIRECTION_NONE: return "none";
    case AVIC_MSTP_DIRECTION_RTS_ACTIVE_HIGH: return "active_high";
    case AVIC_MSTP_DIRECTION_RTS_ACTIVE_LOW: return "active_low";
    case AVIC_MSTP_DIRECTION_KERNEL_RS485: return "kernel_rs485";
    default: return NULL;
    }
}

static int uuid_valid(const char *value)
{
    if (value == NULL || strlen(value) != 36u) return 0;
    for (size_t i = 0; i < 36u; ++i) {
        const char ch = value[i];
        if (i == 8u || i == 13u || i == 18u || i == 23u) {
            if (ch != '-') return 0;
        } else if (!((ch >= '0' && ch <= '9') ||
                     (ch >= 'a' && ch <= 'f') ||
                     (ch >= 'A' && ch <= 'F'))) {
            return 0;
        }
    }
    return 1;
}

static avic_mstp_session_status check_generation(
    const avic_mstp_worker_session *session, uint64_t generation)
{
    if (session == NULL || generation == 0u)
        return AVIC_MSTP_SESSION_INVALID_ARGUMENT;
    if (session->generation != generation)
        return AVIC_MSTP_SESSION_STALE_GENERATION;
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_session_status avic_mstp_worker_initialize(
    avic_mstp_worker_session *session, uint64_t generation)
{
    if (session == NULL || generation == 0u)
        return AVIC_MSTP_SESSION_INVALID_ARGUMENT;
    memset(session, 0, sizeof(*session));
    session->generation = generation;
    session->state = AVIC_MSTP_SESSION_INITIALIZED;
#ifndef _WIN32
    session->serial.fd = -1;
#endif
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_session_status avic_mstp_worker_configure(
    avic_mstp_worker_session *session, uint64_t generation,
    const avic_mstp_config *config, uint32_t inter_octet_timeout_ms,
    uint32_t tx_timeout_ms, avic_mstp_loop_frame_callback on_frame,
    void *callback_context)
{
    const char *direction;
    avic_mstp_session_status generation_status =
        check_generation(session, generation);
    if (generation_status != AVIC_MSTP_SESSION_OK) return generation_status;
    if (session->state != AVIC_MSTP_SESSION_INITIALIZED ||
        config == NULL || inter_octet_timeout_ms == 0u || tx_timeout_ms == 0u)
        return AVIC_MSTP_SESSION_INVALID_TRANSITION;
    if (avic_mstp_config_validate(config) != AVIC_MSTP_CONFIG_OK)
        return AVIC_MSTP_SESSION_CONFIG_REJECTED;
    direction = rts_name(config->direction_control);
    if (direction == NULL) return AVIC_MSTP_SESSION_CONFIG_REJECTED;

    session->config = *config;
    if (!avic_mstp_serial_open(&session->serial, (int)config->baud_rate,
                               direction)) {
        session->state = AVIC_MSTP_SESSION_FAILED;
        return AVIC_MSTP_SESSION_SERIAL_ADOPTION_FAILED;
    }
    session->serial_adopted = true;
    if (avic_mstp_event_loop_init(
            &session->loop, &session->serial, config->station_mac,
            config->max_master, config->max_info_frames, 35u,
            inter_octet_timeout_ms, tx_timeout_ms, on_frame,
            callback_context) != AVIC_MSTP_LOOP_OK) {
        avic_mstp_serial_close(&session->serial);
        session->serial_adopted = false;
        session->state = AVIC_MSTP_SESSION_FAILED;
        return AVIC_MSTP_SESSION_EVENT_LOOP_FAILED;
    }
    session->loop_initialized = true;
    session->state = AVIC_MSTP_SESSION_CONFIGURED;
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_session_status avic_mstp_worker_start(
    avic_mstp_worker_session *session, uint64_t generation)
{
    avic_mstp_session_status generation_status =
        check_generation(session, generation);
    if (generation_status != AVIC_MSTP_SESSION_OK) return generation_status;
    if (session->state != AVIC_MSTP_SESSION_CONFIGURED ||
        !session->serial_adopted || !session->loop_initialized ||
        !session->serial.configured || !session->loop.initialized)
        return AVIC_MSTP_SESSION_INVALID_TRANSITION;
    session->state = AVIC_MSTP_SESSION_READY;
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_event_loop_status avic_mstp_worker_step(
    avic_mstp_worker_session *session, uint64_t generation,
    uint32_t wait_ms)
{
    if (check_generation(session, generation) != AVIC_MSTP_SESSION_OK)
        return AVIC_MSTP_LOOP_INVALID_ARGUMENT;
    if (session->state != AVIC_MSTP_SESSION_READY ||
        !session->loop_initialized)
        return AVIC_MSTP_LOOP_INVALID_ARGUMENT;
    return avic_mstp_event_loop_step(&session->loop, wait_ms);
}

avic_mstp_session_status avic_mstp_worker_stop_prepare(
    avic_mstp_worker_session *session, uint64_t generation,
    const char *lifecycle_attempt_id)
{
    avic_mstp_session_status generation_status =
        check_generation(session, generation);
    if (generation_status != AVIC_MSTP_SESSION_OK) return generation_status;
    if (!uuid_valid(lifecycle_attempt_id))
        return AVIC_MSTP_SESSION_INVALID_STOP_ATTEMPT;
    if (session->state != AVIC_MSTP_SESSION_READY &&
        session->state != AVIC_MSTP_SESSION_CONFIGURED &&
        session->state != AVIC_MSTP_SESSION_FAILED)
        return AVIC_MSTP_SESSION_INVALID_TRANSITION;

    if (session->loop_initialized) {
        avic_mstp_event_loop_request_stop(&session->loop);
        avic_mstp_event_loop_finish(&session->loop);
        session->loop_initialized = false;
    }
    if (session->serial_adopted) {
        avic_mstp_serial_close(&session->serial);
        session->serial_adopted = false;
    }
    session->state = AVIC_MSTP_SESSION_STOPPING;
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_session_status avic_mstp_worker_stop_ack_sent(
    avic_mstp_worker_session *session, uint64_t generation)
{
    avic_mstp_session_status status = check_generation(session, generation);
    if (status != AVIC_MSTP_SESSION_OK) return status;
    if (session->state != AVIC_MSTP_SESSION_STOPPING)
        return AVIC_MSTP_SESSION_INVALID_TRANSITION;
    session->state = AVIC_MSTP_SESSION_WAIT_SUPERVISOR_EOF;
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_session_status avic_mstp_worker_supervisor_eof(
    avic_mstp_worker_session *session, uint64_t generation)
{
    avic_mstp_session_status status = check_generation(session, generation);
    if (status != AVIC_MSTP_SESSION_OK) return status;
    if (session->state != AVIC_MSTP_SESSION_WAIT_SUPERVISOR_EOF)
        return AVIC_MSTP_SESSION_INVALID_TRANSITION;
    session->state = AVIC_MSTP_SESSION_STOPPED;
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_session_status avic_mstp_worker_supervisor_eof_timeout(
    avic_mstp_worker_session *session, uint64_t generation)
{
    avic_mstp_session_status status = check_generation(session, generation);
    if (status != AVIC_MSTP_SESSION_OK) return status;
    if (session->state != AVIC_MSTP_SESSION_WAIT_SUPERVISOR_EOF)
        return AVIC_MSTP_SESSION_INVALID_TRANSITION;
    session->state = AVIC_MSTP_SESSION_FAILED;
    return AVIC_MSTP_SESSION_OK;
}

avic_mstp_session_status avic_mstp_worker_stop(
    avic_mstp_worker_session *session, uint64_t generation,
    const char *lifecycle_attempt_id)
{
    return avic_mstp_worker_stop_prepare(session, generation,
                                         lifecycle_attempt_id);
}
