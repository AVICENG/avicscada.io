#define _POSIX_C_SOURCE 200809L
#ifdef _WIN32
#define _WIN32_WINNT 0x0601
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <errno.h>
#include <time.h>
#endif

#include "avic_worker_uds_client.h"

#include <stdint.h>

static int64_t retry_monotonic_ms(void) {
#ifdef _WIN32
    return (int64_t)GetTickCount64();
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return -1;
    return (int64_t)now.tv_sec * 1000 + (int64_t)(now.tv_nsec / 1000000);
#endif
}

static void retry_sleep_ms(uint32_t milliseconds) {
#ifdef _WIN32
    Sleep(milliseconds);
#else
    struct timespec delay = {
        (time_t)(milliseconds / 1000u),
        (long)(milliseconds % 1000u) * 1000000L
    };
    while (nanosleep(&delay, &delay) != 0 && errno == EINTR) {}
#endif
}

static int retryable(avic_worker_uds_status status, uint16_t nack_code) {
    switch (status) {
        case AVIC_WORKER_UDS_CONNECT_TIMEOUT:
        case AVIC_WORKER_UDS_CONNECT_ERROR:
        case AVIC_WORKER_UDS_IO_TIMEOUT:
        case AVIC_WORKER_UDS_IO_ERROR:
            return 1;
        case AVIC_WORKER_UDS_NACK:
            return nack_code == 1u;
        default:
            return 0;
    }
}

static uint32_t frame_jitter_seed(const uint8_t *frame, size_t frame_length) {
    uint32_t seed = 0x9e3779b9u;
    if (frame && frame_length >= 108u) {
        for (size_t i = 100u; i < 108u; ++i)
            seed = (seed << 5) ^ (seed >> 2) ^ frame[i];
        for (size_t i = 20u; i < 84u && frame[i] != 0; ++i)
            seed = (seed * 33u) ^ frame[i];
    }
    return seed;
}

avic_worker_uds_status avic_worker_send_telemetry_with_retry(
    avic_worker_telemetry_send_fn send_fn,
    void *context,
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    const avic_worker_retry_policy *policy,
    uint16_t *nack_code) {
    int64_t started;
    int64_t deadline;
    uint32_t backoff;
    uint32_t jitter_seed;
    avic_worker_uds_status last_status = AVIC_WORKER_UDS_INVALID_ARGUMENT;

    if (nack_code) *nack_code = 0;
    if (!send_fn || !config || !frame || !policy || !nack_code
        || policy->max_attempts == 0 || policy->max_attempts > 16u
        || policy->initial_backoff_ms == 0
        || policy->max_backoff_ms < policy->initial_backoff_ms
        || policy->max_backoff_ms > 5000u
        || policy->total_deadline_ms == 0 || policy->total_deadline_ms > 60000u
        || config->connect_timeout_ms == 0 || config->io_timeout_ms == 0)
        return AVIC_WORKER_UDS_INVALID_ARGUMENT;

    started = retry_monotonic_ms();
    if (started < 0) return AVIC_WORKER_UDS_IO_ERROR;
    deadline = started + (int64_t)policy->total_deadline_ms;
    backoff = policy->initial_backoff_ms;
    jitter_seed = frame_jitter_seed(frame, frame_length);

    for (uint32_t attempt = 0; attempt < policy->max_attempts; ++attempt) {
        int64_t now = retry_monotonic_ms();
        if (now < 0) return AVIC_WORKER_UDS_IO_ERROR;
        int64_t remaining_signed = deadline - now;
        if (remaining_signed <= 0) return last_status;
        uint32_t remaining = (uint32_t)remaining_signed;

        avic_worker_uds_config attempt_config = *config;
        uint32_t connect_budget = remaining / 2u;
        uint32_t io_budget = remaining - connect_budget;
        if (connect_budget == 0 || io_budget == 0) return last_status;
        if (attempt_config.connect_timeout_ms > connect_budget)
            attempt_config.connect_timeout_ms = connect_budget;
        if (attempt_config.io_timeout_ms > io_budget)
            attempt_config.io_timeout_ms = io_budget;

        *nack_code = 0;
        last_status = send_fn(&attempt_config, frame, frame_length, nack_code, context);
        if (last_status == AVIC_WORKER_UDS_OK
            || !retryable(last_status, *nack_code)
            || attempt + 1u >= policy->max_attempts)
            return last_status;

        now = retry_monotonic_ms();
        if (now < 0) return AVIC_WORKER_UDS_IO_ERROR;
        remaining_signed = deadline - now;
        if (remaining_signed <= 0) return last_status;
        remaining = (uint32_t)remaining_signed;

        uint32_t jitter_span = backoff / 4u;
        uint32_t jitter = jitter_span == 0 ? 0 : jitter_seed % (jitter_span + 1u);
        uint32_t delay = backoff + jitter;
        if (delay > remaining) delay = remaining;
        if (delay > 0) retry_sleep_ms(delay);
        jitter_seed = (jitter_seed * 1664525u) + 1013904223u;
        if (backoff < policy->max_backoff_ms) {
            backoff = backoff > policy->max_backoff_ms / 2u
                ? policy->max_backoff_ms : backoff * 2u;
        }
    }
    return last_status;
}
