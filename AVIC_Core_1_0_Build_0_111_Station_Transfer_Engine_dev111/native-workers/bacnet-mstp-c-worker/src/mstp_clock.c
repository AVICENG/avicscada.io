#include "mstp_clock.h"

#include <stddef.h>
#include <limits.h>

static uint32_t elapsed_saturated(uint64_t now_ms, uint64_t then_ms)
{
    uint64_t elapsed = now_ms - then_ms;
    return elapsed > UINT32_MAX ? UINT32_MAX : (uint32_t)elapsed;
}

avic_mstp_clock_status avic_mstp_clock_init(avic_mstp_clock *clock, uint64_t now_ms)
{
    if (clock == NULL) return AVIC_MSTP_CLOCK_INVALID_ARGUMENT;
    clock->last_rx_ms = now_ms;
    clock->request_started_ms = 0u;
    clock->initialized = true;
    clock->request_active = false;
    return AVIC_MSTP_CLOCK_OK;
}

avic_mstp_clock_status avic_mstp_clock_note_rx(avic_mstp_clock *clock, uint64_t now_ms)
{
    if (clock == NULL || !clock->initialized)
        return AVIC_MSTP_CLOCK_INVALID_ARGUMENT;
    if (now_ms < clock->last_rx_ms ||
        (clock->request_active && now_ms < clock->request_started_ms))
        return AVIC_MSTP_CLOCK_TIME_REGRESSION;
    clock->last_rx_ms = now_ms;
    return AVIC_MSTP_CLOCK_OK;
}

avic_mstp_clock_status avic_mstp_clock_start_request(avic_mstp_clock *clock, uint64_t now_ms)
{
    if (clock == NULL || !clock->initialized)
        return AVIC_MSTP_CLOCK_INVALID_ARGUMENT;
    if (now_ms < clock->last_rx_ms)
        return AVIC_MSTP_CLOCK_TIME_REGRESSION;
    clock->request_started_ms = now_ms;
    clock->request_active = true;
    return AVIC_MSTP_CLOCK_OK;
}

avic_mstp_clock_status avic_mstp_clock_clear_request(avic_mstp_clock *clock)
{
    if (clock == NULL || !clock->initialized)
        return AVIC_MSTP_CLOCK_INVALID_ARGUMENT;
    clock->request_active = false;
    clock->request_started_ms = 0u;
    return AVIC_MSTP_CLOCK_OK;
}

avic_mstp_clock_status avic_mstp_clock_snapshot(
    const avic_mstp_clock *clock, uint64_t now_ms,
    uint32_t *silence_ms, uint32_t *request_elapsed_ms)
{
    if (silence_ms != NULL) *silence_ms = 0u;
    if (request_elapsed_ms != NULL) *request_elapsed_ms = 0u;
    if (clock == NULL || !clock->initialized ||
        silence_ms == NULL || request_elapsed_ms == NULL)
        return AVIC_MSTP_CLOCK_INVALID_ARGUMENT;
    if (now_ms < clock->last_rx_ms ||
        (clock->request_active && now_ms < clock->request_started_ms))
        return AVIC_MSTP_CLOCK_TIME_REGRESSION;
    *silence_ms = elapsed_saturated(now_ms, clock->last_rx_ms);
    if (clock->request_active)
        *request_elapsed_ms = elapsed_saturated(now_ms, clock->request_started_ms);
    return AVIC_MSTP_CLOCK_OK;
}
