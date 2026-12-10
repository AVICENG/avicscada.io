#ifndef AVIC_MSTP_FSM_H
#define AVIC_MSTP_FSM_H

#include "mstp_mac.h"
#include <stdbool.h>
#include <stdint.h>

typedef enum avic_mstp_fsm_frame_type {
    AVIC_MSTP_FSM_TOKEN = 0,
    AVIC_MSTP_FSM_POLL_FOR_MASTER = 1,
    AVIC_MSTP_FSM_REPLY_TO_POLL = 2,
    AVIC_MSTP_FSM_TEST_REQUEST = 3,
    AVIC_MSTP_FSM_TEST_RESPONSE = 4,
    AVIC_MSTP_FSM_DATA_EXPECTING_REPLY = 5,
    AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY = 6,
    AVIC_MSTP_FSM_REPLY_POSTPONED = 7,
    AVIC_MSTP_FSM_UNKNOWN = 255
} avic_mstp_fsm_frame_type;

typedef enum avic_mstp_fsm_action {
    AVIC_MSTP_FSM_ACTION_NONE = 0,
    AVIC_MSTP_FSM_ACTION_SEND_TOKEN,
    AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER,
    AVIC_MSTP_FSM_ACTION_SEND_REPLY_TO_POLL,
    AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME,
    AVIC_MSTP_FSM_ACTION_SEND_REPLY,
    AVIC_MSTP_FSM_ACTION_SEND_REPLY_POSTPONED,
    AVIC_MSTP_FSM_ACTION_DELIVER_FRAME,
    AVIC_MSTP_FSM_ACTION_REQUEST_FAILED,
    AVIC_MSTP_FSM_ACTION_DROP_TOKEN
} avic_mstp_fsm_action;

typedef struct avic_mstp_fsm_input {
    uint32_t silence_ms;
    uint32_t request_elapsed_ms;
    uint16_t event_count;
    bool received_valid_frame;
    bool received_invalid_frame;
    uint8_t source_address;
    uint8_t destination_address;
    avic_mstp_fsm_frame_type frame_type;
    bool queued_frame_available;
    bool queued_frame_expects_reply;
    bool queued_frame_is_broadcast;
    uint8_t queued_destination_address;
    avic_mstp_fsm_frame_type queued_frame_type;
    bool reply_available;
    bool release_request;
} avic_mstp_fsm_input;

typedef struct avic_mstp_fsm {
    avic_mstp_mac_timing timing;
    avic_mstp_mac_state state;
    uint8_t next_station;
    uint8_t poll_station;
    uint16_t token_count;
    uint16_t frame_count;
    uint8_t retry_count;
    uint8_t expected_reply_address;
    avic_mstp_fsm_frame_type expected_reply_type;
    uint8_t pending_reply_address;
    avic_mstp_fsm_frame_type pending_reply_type;
    bool sole_master;
} avic_mstp_fsm;

typedef struct avic_mstp_fsm_output {
    avic_mstp_fsm_action action;
    avic_mstp_mac_state previous_state;
    avic_mstp_mac_state next_state;
    bool state_changed;
    uint8_t source_address;
    uint8_t destination_address;
    avic_mstp_fsm_frame_type outbound_frame_type;
} avic_mstp_fsm_output;

avic_mstp_mac_status avic_mstp_fsm_init(
    avic_mstp_fsm *fsm, uint16_t station_address, uint16_t max_master,
    uint16_t max_info_frames, uint16_t usage_timeout_ms);

/* One deterministic transition per call. Caller owns clocks, UART and SendFrame. */
bool avic_mstp_fsm_step(
    avic_mstp_fsm *fsm, const avic_mstp_fsm_input *input,
    avic_mstp_fsm_output *output);

#endif
