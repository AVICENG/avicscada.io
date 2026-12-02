#include "mstp_mac.h"

#include <stddef.h>

avic_mstp_mac_status avic_mstp_mac_timing_init(
    avic_mstp_mac_timing *timing,
    uint16_t station_address,
    uint16_t max_master,
    uint16_t max_info_frames,
    uint16_t usage_timeout_ms)
{
    if (timing == NULL) return AVIC_MSTP_MAC_INVALID_ARGUMENT;
    if (station_address > 127u) return AVIC_MSTP_MAC_INVALID_STATION;
    if (max_master > 127u || max_master < station_address)
        return AVIC_MSTP_MAC_INVALID_MAX_MASTER;
    if (max_info_frames == 0u || max_info_frames > 255u)
        return AVIC_MSTP_MAC_INVALID_MAX_INFO_FRAMES;
    /* BACnet permits Tusage_timeout in the inclusive range 20..100 ms. */
    if (usage_timeout_ms < 20u || usage_timeout_ms > 100u)
        return AVIC_MSTP_MAC_INVALID_USAGE_TIMEOUT;

    timing->station_address = (uint8_t)station_address;
    timing->max_master = (uint8_t)max_master;
    timing->max_info_frames = (uint8_t)max_info_frames;
    timing->usage_timeout_ms = usage_timeout_ms;
    timing->no_token_timeout_ms = 500u;
    timing->reply_timeout_ms = 255u;
    timing->slot_width_ms = 10u;
    timing->reply_delay_ms = 250u;
    timing->poll_interval_tokens = 50u;
    timing->token_retries = 1u;
    timing->min_activity_octets = 4u;
    return AVIC_MSTP_MAC_OK;
}

uint32_t avic_mstp_mac_token_slot_start_ms(const avic_mstp_mac_timing *timing)
{
    if (timing == NULL) return 0u;
    return (uint32_t)timing->no_token_timeout_ms +
        ((uint32_t)timing->slot_width_ms * (uint32_t)timing->station_address);
}

uint32_t avic_mstp_mac_token_slot_end_ms(const avic_mstp_mac_timing *timing)
{
    if (timing == NULL) return 0u;
    return (uint32_t)timing->no_token_timeout_ms +
        ((uint32_t)timing->slot_width_ms *
         ((uint32_t)timing->station_address + 1u));
}

const char *avic_mstp_mac_state_name(avic_mstp_mac_state state)
{
    static const char *const names[AVIC_MSTP_MAC_STATE_COUNT] = {
        "INITIALIZE", "IDLE", "USE_TOKEN", "WAIT_FOR_REPLY",
        "DONE_WITH_TOKEN", "PASS_TOKEN", "NO_TOKEN",
        "POLL_FOR_MASTER", "ANSWER_DATA_REQUEST"
    };
    if ((unsigned)state >= (unsigned)AVIC_MSTP_MAC_STATE_COUNT)
        return "INVALID_STATE";
    return names[state];
}

const char *avic_mstp_mac_status_name(avic_mstp_mac_status status)
{
    switch (status) {
    case AVIC_MSTP_MAC_OK: return "OK";
    case AVIC_MSTP_MAC_INVALID_ARGUMENT: return "INVALID_ARGUMENT";
    case AVIC_MSTP_MAC_INVALID_STATION: return "INVALID_STATION";
    case AVIC_MSTP_MAC_INVALID_MAX_MASTER: return "INVALID_MAX_MASTER";
    case AVIC_MSTP_MAC_INVALID_MAX_INFO_FRAMES: return "INVALID_MAX_INFO_FRAMES";
    case AVIC_MSTP_MAC_INVALID_USAGE_TIMEOUT: return "INVALID_USAGE_TIMEOUT";
    default: return "UNKNOWN_STATUS";
    }
}
