#include "mstp_rx_fsm_bridge.h"

#include <string.h>

typedef struct feed_context {
    avic_mstp_rx_fsm_bridge *bridge;
    const avic_mstp_fsm_input *frame_context;
    uint64_t now_ms;
    avic_mstp_fsm_transition_callback callback;
    void *callback_context;
} feed_context;

static bool map_frame_type(avic_mstp_frame_type source,
                           avic_mstp_fsm_frame_type *destination)
{
    if (destination == NULL) return false;
    switch (source) {
    case AVIC_MSTP_FRAME_TOKEN: *destination = AVIC_MSTP_FSM_TOKEN; return true;
    case AVIC_MSTP_FRAME_POLL_FOR_MASTER: *destination = AVIC_MSTP_FSM_POLL_FOR_MASTER; return true;
    case AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER: *destination = AVIC_MSTP_FSM_REPLY_TO_POLL; return true;
    case AVIC_MSTP_FRAME_TEST_REQUEST: *destination = AVIC_MSTP_FSM_TEST_REQUEST; return true;
    case AVIC_MSTP_FRAME_TEST_RESPONSE: *destination = AVIC_MSTP_FSM_TEST_RESPONSE; return true;
    case AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY: *destination = AVIC_MSTP_FSM_DATA_EXPECTING_REPLY; return true;
    case AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY: *destination = AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY; return true;
    case AVIC_MSTP_FRAME_REPLY_POSTPONED: *destination = AVIC_MSTP_FSM_REPLY_POSTPONED; return true;
    default: return false;
    }
}

avic_mstp_mac_status avic_mstp_rx_fsm_bridge_init_at(
    avic_mstp_rx_fsm_bridge *bridge, uint16_t station_address,
    uint16_t max_master, uint16_t max_info_frames,
    uint16_t usage_timeout_ms, uint64_t now_ms)
{
    avic_mstp_mac_status status;
    avic_mstp_fsm_input initial_input;
    avic_mstp_fsm_output initial_output;
    if (bridge == NULL) return AVIC_MSTP_MAC_INVALID_ARGUMENT;
    memset(bridge, 0, sizeof(*bridge));
    avic_mstp_rx_parser_init(&bridge->parser);
    status = avic_mstp_fsm_init(&bridge->fsm, station_address, max_master,
                                max_info_frames, usage_timeout_ms);
    if (status != AVIC_MSTP_MAC_OK) return status;
    if (avic_mstp_clock_init(&bridge->clock, now_ms) != AVIC_MSTP_CLOCK_OK)
        return AVIC_MSTP_MAC_INVALID_ARGUMENT;
    bridge->now_ms = now_ms;
    memset(&initial_input, 0, sizeof(initial_input));
    initial_input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!avic_mstp_fsm_step(&bridge->fsm, &initial_input, &initial_output))
        return AVIC_MSTP_MAC_INVALID_ARGUMENT;
    return AVIC_MSTP_MAC_OK;
}

avic_mstp_mac_status avic_mstp_rx_fsm_bridge_init(
    avic_mstp_rx_fsm_bridge *bridge, uint16_t station_address,
    uint16_t max_master, uint16_t max_info_frames, uint16_t usage_timeout_ms)
{
    return avic_mstp_rx_fsm_bridge_init_at(bridge, station_address, max_master,
                                           max_info_frames, usage_timeout_ms, 0u);
}

static void on_decoded_frame(const avic_mstp_frame *frame, void *context)
{
    feed_context *feed = (feed_context *)context;
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    avic_mstp_fsm_frame_type frame_type;
    uint32_t silence_ms = 0u;
    uint32_t request_elapsed_ms = 0u;

    if (frame == NULL || feed == NULL || feed->bridge == NULL ||
        feed->frame_context == NULL ||
        !map_frame_type(frame->type, &frame_type) ||
        avic_mstp_clock_note_rx(&feed->bridge->clock, feed->now_ms) != AVIC_MSTP_CLOCK_OK ||
        avic_mstp_clock_snapshot(&feed->bridge->clock, feed->now_ms,
            &silence_ms, &request_elapsed_ms) != AVIC_MSTP_CLOCK_OK) {
        if (feed != NULL && feed->bridge != NULL)
            ++feed->bridge->transitions_rejected;
        return;
    }

    input = *feed->frame_context;
    input.silence_ms = silence_ms;
    input.request_elapsed_ms = request_elapsed_ms;
    input.received_valid_frame = true;
    input.received_invalid_frame = false;
    input.source_address = frame->source;
    input.destination_address = frame->destination;
    input.frame_type = frame_type;

    if (!avic_mstp_fsm_step(&feed->bridge->fsm, &input, &output)) {
        ++feed->bridge->transitions_rejected;
        return;
    }
    ++feed->bridge->transitions_ok;
    if (feed->callback != NULL)
        feed->callback(frame, &output, feed->callback_context);
}

size_t avic_mstp_rx_fsm_bridge_feed_at(
    avic_mstp_rx_fsm_bridge *bridge, const uint8_t *bytes, size_t length,
    uint64_t now_ms, const avic_mstp_fsm_input *frame_context,
    avic_mstp_fsm_transition_callback callback, void *callback_context)
{
    feed_context context;
    if (bridge == NULL || frame_context == NULL || (!bytes && length > 0u) ||
        now_ms < bridge->now_ms)
        return 0u;
    /* Niagara's receiveFrame is byte-oriented: physical bus activity resets
       silence timing even when the current chunk is only a partial frame or
       later fails CRC. Do this before parsing, not only in on_decoded_frame. */
    if (length > 0u &&
        avic_mstp_clock_note_rx(&bridge->clock, now_ms) != AVIC_MSTP_CLOCK_OK)
        return 0u;
    bridge->now_ms = now_ms;
    context.bridge = bridge;
    context.frame_context = frame_context;
    context.now_ms = now_ms;
    context.callback = callback;
    context.callback_context = callback_context;
    return avic_mstp_rx_parser_feed(&bridge->parser, bytes, length,
                                    on_decoded_frame, &context);
}

size_t avic_mstp_rx_fsm_bridge_feed(
    avic_mstp_rx_fsm_bridge *bridge, const uint8_t *bytes, size_t length,
    const avic_mstp_fsm_input *frame_context,
    avic_mstp_fsm_transition_callback callback, void *callback_context)
{
    if (bridge == NULL) return 0u;
    return avic_mstp_rx_fsm_bridge_feed_at(bridge, bytes, length, bridge->now_ms,
        frame_context, callback, callback_context);
}

bool avic_mstp_rx_fsm_bridge_tick_at(
    avic_mstp_rx_fsm_bridge *bridge, uint64_t now_ms,
    const avic_mstp_fsm_input *runtime_context,
    avic_mstp_fsm_tick_callback callback, void *callback_context)
{
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    uint32_t silence_ms = 0u;
    uint32_t request_elapsed_ms = 0u;
    if (bridge == NULL || runtime_context == NULL || now_ms < bridge->now_ms ||
        avic_mstp_clock_snapshot(&bridge->clock, now_ms, &silence_ms,
            &request_elapsed_ms) != AVIC_MSTP_CLOCK_OK)
        return false;
    input = *runtime_context;
    input.silence_ms = silence_ms;
    input.request_elapsed_ms = request_elapsed_ms;
    input.received_valid_frame = false;
    input.received_invalid_frame = false;
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!avic_mstp_fsm_step(&bridge->fsm, &input, &output)) {
        ++bridge->transitions_rejected;
        return false;
    }
    bridge->now_ms = now_ms;
    ++bridge->transitions_ok;
    if (callback != NULL) callback(&output, callback_context);
    return true;
}

avic_mstp_clock_status avic_mstp_rx_fsm_bridge_request_started_at(
    avic_mstp_rx_fsm_bridge *bridge, uint64_t now_ms)
{
    if (bridge == NULL || now_ms < bridge->now_ms)
        return AVIC_MSTP_CLOCK_TIME_REGRESSION;
    if (avic_mstp_clock_start_request(&bridge->clock, now_ms) != AVIC_MSTP_CLOCK_OK)
        return AVIC_MSTP_CLOCK_TIME_REGRESSION;
    bridge->now_ms = now_ms;
    return AVIC_MSTP_CLOCK_OK;
}

avic_mstp_clock_status avic_mstp_rx_fsm_bridge_request_cleared(
    avic_mstp_rx_fsm_bridge *bridge)
{
    if (bridge == NULL) return AVIC_MSTP_CLOCK_INVALID_ARGUMENT;
    return avic_mstp_clock_clear_request(&bridge->clock);
}
