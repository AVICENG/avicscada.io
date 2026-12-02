#include "mstp_mac.h"

#include <stdio.h>

static int check(const char *name, int condition)
{
    if (!condition) {
        fprintf(stderr, "%s: failed\n", name);
        return 0;
    }
    return 1;
}

int main(void)
{
    avic_mstp_mac_timing timing;
    if (!check("valid_profile",
        avic_mstp_mac_timing_init(&timing, 7u, 127u, 4u, 35u) ==
            AVIC_MSTP_MAC_OK)) return 1;
    if (!check("normative_fixed_timers",
        timing.no_token_timeout_ms == 500u &&
        timing.reply_timeout_ms == 255u &&
        timing.slot_width_ms == 10u &&
        timing.reply_delay_ms == 250u &&
        timing.poll_interval_tokens == 50u &&
        timing.token_retries == 1u &&
        timing.min_activity_octets == 4u)) return 1;
    if (!check("station_slot_start",
        avic_mstp_mac_token_slot_start_ms(&timing) == 570u)) return 1;
    if (!check("station_slot_end_exclusive",
        avic_mstp_mac_token_slot_end_ms(&timing) == 580u)) return 1;
    if (!check("max_station_slot_bounded",
        avic_mstp_mac_timing_init(&timing, 127u, 127u, 255u, 100u) ==
            AVIC_MSTP_MAC_OK &&
        avic_mstp_mac_token_slot_start_ms(&timing) == 1770u &&
        avic_mstp_mac_token_slot_end_ms(&timing) == 1780u)) return 1;
    if (!check("station_over_127_rejected",
        avic_mstp_mac_timing_init(&timing, 128u, 127u, 1u, 20u) ==
            AVIC_MSTP_MAC_INVALID_STATION)) return 1;
    if (!check("max_master_below_station_rejected",
        avic_mstp_mac_timing_init(&timing, 8u, 7u, 1u, 20u) ==
            AVIC_MSTP_MAC_INVALID_MAX_MASTER)) return 1;
    if (!check("max_master_over_127_rejected",
        avic_mstp_mac_timing_init(&timing, 1u, 128u, 1u, 20u) ==
            AVIC_MSTP_MAC_INVALID_MAX_MASTER)) return 1;
    if (!check("zero_info_frames_rejected",
        avic_mstp_mac_timing_init(&timing, 1u, 127u, 0u, 20u) ==
            AVIC_MSTP_MAC_INVALID_MAX_INFO_FRAMES)) return 1;
    if (!check("usage_timeout_lower_boundary",
        avic_mstp_mac_timing_init(&timing, 1u, 127u, 1u, 20u) ==
            AVIC_MSTP_MAC_OK)) return 1;
    if (!check("usage_timeout_upper_boundary",
        avic_mstp_mac_timing_init(&timing, 1u, 127u, 1u, 100u) ==
            AVIC_MSTP_MAC_OK)) return 1;
    if (!check("usage_timeout_below_range_rejected",
        avic_mstp_mac_timing_init(&timing, 1u, 127u, 1u, 19u) ==
            AVIC_MSTP_MAC_INVALID_USAGE_TIMEOUT)) return 1;
    if (!check("usage_timeout_above_range_rejected",
        avic_mstp_mac_timing_init(&timing, 1u, 127u, 1u, 101u) ==
            AVIC_MSTP_MAC_INVALID_USAGE_TIMEOUT)) return 1;
    if (!check("null_profile_rejected",
        avic_mstp_mac_timing_init(NULL, 1u, 127u, 1u, 20u) ==
            AVIC_MSTP_MAC_INVALID_ARGUMENT)) return 1;
    if (!check("state_names_include_normative_answer_state",
        avic_mstp_mac_state_name(AVIC_MSTP_MAC_ANSWER_DATA_REQUEST)[0] == 'A' &&
        avic_mstp_mac_state_name(AVIC_MSTP_MAC_POLL_FOR_MASTER)[0] == 'P' &&
        avic_mstp_mac_state_name(AVIC_MSTP_MAC_STATE_COUNT) != NULL)) return 1;
    puts("bacnet_mstp_mac_tests=passed");
    return 0;
}
