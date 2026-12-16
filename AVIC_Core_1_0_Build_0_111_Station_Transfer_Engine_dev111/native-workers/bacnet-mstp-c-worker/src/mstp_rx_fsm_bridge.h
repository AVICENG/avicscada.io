#ifndef AVIC_MSTP_RX_FSM_BRIDGE_H
#define AVIC_MSTP_RX_FSM_BRIDGE_H

#include "mstp_clock.h"
#include "mstp_fsm.h"
#include "mstp_rx_parser.h"

#include <stddef.h>
#include <stdint.h>

typedef void (*avic_mstp_fsm_transition_callback)(
    const avic_mstp_frame *frame,
    const avic_mstp_fsm_output *output,
    void *context);

typedef void (*avic_mstp_fsm_tick_callback)(
    const avic_mstp_fsm_output *output, void *context);

typedef struct avic_mstp_rx_fsm_bridge {
    avic_mstp_rx_parser parser;
    avic_mstp_fsm fsm;
    avic_mstp_clock clock;
    uint64_t now_ms;
    uint64_t transitions_ok;
    uint64_t transitions_rejected;
} avic_mstp_rx_fsm_bridge;

/* Explicit monotonic-time entry point used by the worker runtime. */
avic_mstp_mac_status avic_mstp_rx_fsm_bridge_init_at(
    avic_mstp_rx_fsm_bridge *bridge, uint16_t station_address,
    uint16_t max_master, uint16_t max_info_frames,
    uint16_t usage_timeout_ms, uint64_t now_ms);

/* Compatibility initializer; new runtime code should use init_at. */
avic_mstp_mac_status avic_mstp_rx_fsm_bridge_init(
    avic_mstp_rx_fsm_bridge *bridge, uint16_t station_address,
    uint16_t max_master, uint16_t max_info_frames,
    uint16_t usage_timeout_ms);

/*
 * Applies one transition per decoded frame. A valid RX frame resets the
 * silence clock; request elapsed time remains anchored to request TX.
 */
size_t avic_mstp_rx_fsm_bridge_feed_at(
    avic_mstp_rx_fsm_bridge *bridge, const uint8_t *bytes, size_t length,
    uint64_t now_ms, const avic_mstp_fsm_input *frame_context,
    avic_mstp_fsm_transition_callback callback, void *callback_context);

/* Compatibility feed uses the last supplied monotonic timestamp. */
size_t avic_mstp_rx_fsm_bridge_feed(
    avic_mstp_rx_fsm_bridge *bridge, const uint8_t *bytes, size_t length,
    const avic_mstp_fsm_input *frame_context,
    avic_mstp_fsm_transition_callback callback, void *callback_context);

/* Advances MAC timers even when no RX octet/frame arrives. */
bool avic_mstp_rx_fsm_bridge_tick_at(
    avic_mstp_rx_fsm_bridge *bridge, uint64_t now_ms,
    const avic_mstp_fsm_input *runtime_context,
    avic_mstp_fsm_tick_callback callback, void *callback_context);

/* Call immediately after transmitting a request frame expecting a reply. */
avic_mstp_clock_status avic_mstp_rx_fsm_bridge_request_started_at(
    avic_mstp_rx_fsm_bridge *bridge, uint64_t now_ms);
avic_mstp_clock_status avic_mstp_rx_fsm_bridge_request_cleared(
    avic_mstp_rx_fsm_bridge *bridge);

#endif
