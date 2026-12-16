#include "mstp_clock.h"

#include <stdio.h>
#include <stdint.h>

static int check(const char *name, int ok)
{
    if (!ok) fprintf(stderr, "%s: failed\n", name);
    return ok;
}

int main(void)
{
    avic_mstp_clock clock;
    uint32_t silence = 0u, request = 0u;
    if (!check("init", avic_mstp_clock_init(&clock, 1000u) == AVIC_MSTP_CLOCK_OK)) return 1;
    if (!check("initial_silence", avic_mstp_clock_snapshot(&clock, 1255u, &silence, &request) == AVIC_MSTP_CLOCK_OK && silence == 255u && request == 0u)) return 1;
    if (!check("rx_resets_silence", avic_mstp_clock_note_rx(&clock, 1300u) == AVIC_MSTP_CLOCK_OK && avic_mstp_clock_snapshot(&clock, 1310u, &silence, &request) == AVIC_MSTP_CLOCK_OK && silence == 10u)) return 1;
    if (!check("request_elapsed", avic_mstp_clock_start_request(&clock, 1320u) == AVIC_MSTP_CLOCK_OK && avic_mstp_clock_snapshot(&clock, 1450u, &silence, &request) == AVIC_MSTP_CLOCK_OK && request == 130u)) return 1;
    if (!check("request_clear", avic_mstp_clock_clear_request(&clock) == AVIC_MSTP_CLOCK_OK && avic_mstp_clock_snapshot(&clock, 1500u, &silence, &request) == AVIC_MSTP_CLOCK_OK && request == 0u)) return 1;
    if (!check("rx_time_regression_rejected", avic_mstp_clock_note_rx(&clock, 1299u) == AVIC_MSTP_CLOCK_TIME_REGRESSION)) return 1;
    if (!check("snapshot_time_regression_rejected", avic_mstp_clock_snapshot(&clock, 1299u, &silence, &request) == AVIC_MSTP_CLOCK_TIME_REGRESSION)) return 1;
    if (!check("saturates_u32", avic_mstp_clock_snapshot(&clock, UINT64_MAX, &silence, &request) == AVIC_MSTP_CLOCK_OK && silence == UINT32_MAX)) return 1;
    if (!check("null_rejected", avic_mstp_clock_init(NULL, 0u) == AVIC_MSTP_CLOCK_INVALID_ARGUMENT)) return 1;
    puts("bacnet_mstp_clock_tests=passed");
    return 0;
}
