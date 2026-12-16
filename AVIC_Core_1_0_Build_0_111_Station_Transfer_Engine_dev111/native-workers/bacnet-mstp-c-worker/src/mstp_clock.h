#ifndef AVIC_MSTP_CLOCK_H
#define AVIC_MSTP_CLOCK_H

#include <stdbool.h>
#include <stdint.h>

typedef enum avic_mstp_clock_status {
    AVIC_MSTP_CLOCK_OK = 0,
    AVIC_MSTP_CLOCK_INVALID_ARGUMENT,
    AVIC_MSTP_CLOCK_TIME_REGRESSION
} avic_mstp_clock_status;

typedef struct avic_mstp_clock {
    uint64_t last_rx_ms;
    uint64_t request_started_ms;
    bool initialized;
    bool request_active;
} avic_mstp_clock;

/* Caller supplies a monotonic millisecond clock; this module never reads wall time. */
avic_mstp_clock_status avic_mstp_clock_init(avic_mstp_clock *clock, uint64_t now_ms);
avic_mstp_clock_status avic_mstp_clock_note_rx(avic_mstp_clock *clock, uint64_t now_ms);
avic_mstp_clock_status avic_mstp_clock_start_request(avic_mstp_clock *clock, uint64_t now_ms);
avic_mstp_clock_status avic_mstp_clock_clear_request(avic_mstp_clock *clock);
avic_mstp_clock_status avic_mstp_clock_snapshot(
    const avic_mstp_clock *clock, uint64_t now_ms,
    uint32_t *silence_ms, uint32_t *request_elapsed_ms);

#endif
