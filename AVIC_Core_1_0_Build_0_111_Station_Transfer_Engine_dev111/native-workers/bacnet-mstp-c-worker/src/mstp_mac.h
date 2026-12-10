#ifndef AVIC_MSTP_MAC_H
#define AVIC_MSTP_MAC_H

#include <stdint.h>

/*
 * BACnet MS/TP master MAC vocabulary and timing profile.
 * This module contains no serial I/O, frame transmission, or token FSM.
 * Timing values are derived from the normative Clause 9.5.2/9.5.6 profile.
 */

typedef enum avic_mstp_mac_state {
    AVIC_MSTP_MAC_INITIALIZE = 0,
    AVIC_MSTP_MAC_IDLE,
    AVIC_MSTP_MAC_USE_TOKEN,
    AVIC_MSTP_MAC_WAIT_FOR_REPLY,
    AVIC_MSTP_MAC_DONE_WITH_TOKEN,
    AVIC_MSTP_MAC_PASS_TOKEN,
    AVIC_MSTP_MAC_NO_TOKEN,
    AVIC_MSTP_MAC_POLL_FOR_MASTER,
    AVIC_MSTP_MAC_ANSWER_DATA_REQUEST,
    AVIC_MSTP_MAC_STATE_COUNT
} avic_mstp_mac_state;

typedef enum avic_mstp_mac_status {
    AVIC_MSTP_MAC_OK = 0,
    AVIC_MSTP_MAC_INVALID_ARGUMENT,
    AVIC_MSTP_MAC_INVALID_STATION,
    AVIC_MSTP_MAC_INVALID_MAX_MASTER,
    AVIC_MSTP_MAC_INVALID_MAX_INFO_FRAMES,
    AVIC_MSTP_MAC_INVALID_USAGE_TIMEOUT
} avic_mstp_mac_status;

typedef struct avic_mstp_mac_timing {
    uint8_t station_address;
    uint8_t max_master;
    uint8_t max_info_frames;
    uint16_t usage_timeout_ms;
    uint16_t no_token_timeout_ms;
    uint16_t reply_timeout_ms;
    uint16_t slot_width_ms;
    uint16_t reply_delay_ms;
    uint8_t poll_interval_tokens;
    uint8_t token_retries;
    uint8_t min_activity_octets;
} avic_mstp_mac_timing;

/* Validates the station profile and fills the normative timing constants. */
avic_mstp_mac_status avic_mstp_mac_timing_init(
    avic_mstp_mac_timing *timing,
    uint16_t station_address,
    uint16_t max_master,
    uint16_t max_info_frames,
    uint16_t usage_timeout_ms);

/* Per-station recovery slot: [Tno_token + Tslot*TS, Tno_token + Tslot*(TS+1)). */
uint32_t avic_mstp_mac_token_slot_start_ms(const avic_mstp_mac_timing *timing);
uint32_t avic_mstp_mac_token_slot_end_ms(const avic_mstp_mac_timing *timing);

const char *avic_mstp_mac_state_name(avic_mstp_mac_state state);
const char *avic_mstp_mac_status_name(avic_mstp_mac_status status);

#endif
