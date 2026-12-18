#ifndef AVIC_MSTP_RX_FSM_BRIDGE_H
#define AVIC_MSTP_RX_FSM_BRIDGE_H

#include "mstp_fsm.h"
#include "mstp_rx_parser.h"

#include <stddef.h>
#include <stdint.h>

typedef void (*avic_mstp_fsm_transition_callback)(
    const avic_mstp_frame *frame,
    const avic_mstp_fsm_output *output,
    void *context);

typedef struct avic_mstp_rx_fsm_bridge {
    avic_mstp_rx_parser parser;
    avic_mstp_fsm fsm;
    uint64_t transitions_ok;
    uint64_t transitions_rejected;
} avic_mstp_rx_fsm_bridge;

avic_mstp_mac_status avic_mstp_rx_fsm_bridge_init(
    avic_mstp_rx_fsm_bridge *bridge,
    uint16_t station_address,
    uint16_t max_master,
    uint16_t max_info_frames,
    uint16_t usage_timeout_ms);

/*
 * Applies one FSM transition per decoded frame. frame_context supplies live
 * timing/queue/reply inputs; received-frame fields are overwritten from the
 * decoded frame. Caller owns UART timing, TX scheduling and physical I/O.
 */
size_t avic_mstp_rx_fsm_bridge_feed(
    avic_mstp_rx_fsm_bridge *bridge,
    const uint8_t *bytes,
    size_t length,
    const avic_mstp_fsm_input *frame_context,
    avic_mstp_fsm_transition_callback callback,
    void *callback_context);

#endif
