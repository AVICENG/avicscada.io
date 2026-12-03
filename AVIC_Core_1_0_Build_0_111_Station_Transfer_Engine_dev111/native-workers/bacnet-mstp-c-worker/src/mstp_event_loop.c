#define _DEFAULT_SOURCE
#include "mstp_event_loop.h"

#include <errno.h>
#include <limits.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <time.h>
#endif

enum { RX_BUFFER_CAPACITY = 256u };

static int monotonic_ms(uint64_t *value)
{
    if (value == NULL) return 0;
#ifdef _WIN32
    *value = (uint64_t)GetTickCount64();
    return 1;
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0;
    *value = (uint64_t)now.tv_sec * 1000u +
             (uint64_t)now.tv_nsec / 1000000u;
    return 1;
#endif
}

static uint32_t elapsed_ms(uint64_t now, uint64_t then)
{
    uint64_t elapsed = now >= then ? now - then : 0u;
    return elapsed > UINT32_MAX ? UINT32_MAX : (uint32_t)elapsed;
}

static avic_mstp_event_loop_status dispatch_action(
    avic_mstp_event_loop *loop, const avic_mstp_fsm_output *output,
    uint64_t now)
{
    avic_mstp_runtime_status status;
    if (output->action == AVIC_MSTP_FSM_ACTION_SEND_REPLY ||
        output->action == AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME) {
        return AVIC_MSTP_LOOP_APPLICATION_PAYLOAD_REQUIRED;
    }
    status = avic_mstp_runtime_send_action(
        loop->serial, output, NULL, 0u, (int)loop->tx_timeout_ms);
    if (status == AVIC_MSTP_RUNTIME_NO_FRAME) return AVIC_MSTP_LOOP_OK;
    if (status != AVIC_MSTP_RUNTIME_OK) return AVIC_MSTP_LOOP_TX_FAILED;

    loop->last_bus_activity_ms = now;
    loop->event_count = 0u;
    return AVIC_MSTP_LOOP_OK;
}

static void on_decoded_frame(const avic_mstp_frame *frame,
                             const avic_mstp_fsm_output *output,
                             void *context)
{
    avic_mstp_event_loop *loop = (avic_mstp_event_loop *)context;
    uint64_t now;
    if (loop == NULL || frame == NULL || output == NULL) return;
    now = loop->current_event_time_ms;
    if (now == 0u && !monotonic_ms(&now)) {
        loop->last_status = AVIC_MSTP_LOOP_CLOCK_FAILED;
        return;
    }
    if (output->state_changed) loop->state_entered_ms = now;
    loop->last_status = dispatch_action(loop, output, now);
    if (loop->last_status == AVIC_MSTP_LOOP_OK && loop->on_frame != NULL)
        loop->on_frame(frame, output, loop->callback_context);
}

static avic_mstp_event_loop_status apply_invalid_frame(
    avic_mstp_event_loop *loop, uint64_t now)
{
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    input.received_invalid_frame = true;
    input.silence_ms = elapsed_ms(now, loop->last_bus_activity_ms);
    input.event_count = loop->event_count;
    if (!avic_mstp_fsm_step(&loop->bridge.fsm, &input, &output))
        return AVIC_MSTP_LOOP_FSM_FAILED;
    return dispatch_action(loop, &output, now);
}

avic_mstp_event_loop_status avic_mstp_event_loop_init(
    avic_mstp_event_loop *loop,
    avic_mstp_serial *serial,
    uint16_t station_address,
    uint16_t max_master,
    uint16_t max_info_frames,
    uint16_t usage_timeout_ms,
    uint32_t inter_octet_timeout_ms,
    uint32_t tx_timeout_ms,
    avic_mstp_loop_frame_callback on_frame,
    void *callback_context)
{
    uint64_t now = 0u;
    if (loop == NULL || serial == NULL || !serial->configured ||
        inter_octet_timeout_ms == 0u || tx_timeout_ms == 0u ||
        tx_timeout_ms > (uint32_t)INT_MAX)
        return AVIC_MSTP_LOOP_INVALID_ARGUMENT;

    memset(loop, 0, sizeof(*loop));
    if (avic_mstp_rx_fsm_bridge_init(
            &loop->bridge, station_address, max_master,
            max_info_frames, usage_timeout_ms) != AVIC_MSTP_MAC_OK)
        return AVIC_MSTP_LOOP_INVALID_ARGUMENT;
    if (!monotonic_ms(&now)) return AVIC_MSTP_LOOP_CLOCK_FAILED;

    loop->serial = serial;
    loop->last_bus_activity_ms = now;
    loop->last_rx_byte_ms = now;
    loop->state_entered_ms = now;
    loop->current_event_time_ms = now;
    loop->inter_octet_timeout_ms = inter_octet_timeout_ms;
    loop->tx_timeout_ms = tx_timeout_ms;
    loop->on_frame = on_frame;
    loop->callback_context = callback_context;
    loop->initialized = true;
    loop->last_status = AVIC_MSTP_LOOP_OK;
    return AVIC_MSTP_LOOP_OK;
}

avic_mstp_event_loop_status avic_mstp_event_loop_on_serial_rx(
    avic_mstp_event_loop *loop, const uint8_t *bytes, size_t length,
    uint64_t now_ms)
{
    size_t offset;
    if (loop == NULL || !loop->initialized || loop->serial == NULL ||
        (bytes == NULL && length != 0u))
        return AVIC_MSTP_LOOP_INVALID_ARGUMENT;
    if (loop->stop_requested || loop->stopped)
        return AVIC_MSTP_LOOP_STOPPED;

    for (offset = 0u; offset < length; ++offset) {
        uint64_t bad_before;
        avic_mstp_fsm_input frame_context;
        if (loop->bridge.parser.state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST &&
            elapsed_ms(now_ms, loop->last_rx_byte_ms) >=
                loop->inter_octet_timeout_ms) {
            avic_mstp_rx_parser_abort_partial(&loop->bridge.parser);
            loop->last_status = apply_invalid_frame(loop, now_ms);
            if (loop->last_status != AVIC_MSTP_LOOP_OK)
                return loop->last_status;
        }

        loop->last_bus_activity_ms = now_ms;
        loop->last_rx_byte_ms = now_ms;
        loop->current_event_time_ms = now_ms;
        if (loop->event_count < UINT16_MAX) ++loop->event_count;
        bad_before = loop->bridge.parser.bad_header_crc +
                     loop->bridge.parser.bad_data_crc +
                     loop->bridge.parser.malformed_frames;
        memset(&frame_context, 0, sizeof(frame_context));
        frame_context.frame_type = AVIC_MSTP_FSM_UNKNOWN;
        frame_context.event_count = loop->event_count;
        loop->last_status = AVIC_MSTP_LOOP_OK;
        (void)avic_mstp_rx_fsm_bridge_feed(
            &loop->bridge, &bytes[offset], 1u, &frame_context,
            on_decoded_frame, loop);
        if (loop->last_status != AVIC_MSTP_LOOP_OK)
            return loop->last_status;
        if (loop->bridge.parser.bad_header_crc +
                loop->bridge.parser.bad_data_crc +
                loop->bridge.parser.malformed_frames > bad_before) {
            loop->last_status = apply_invalid_frame(loop, now_ms);
            if (loop->last_status != AVIC_MSTP_LOOP_OK)
                return loop->last_status;
        }
    }
    return length == 0u ? AVIC_MSTP_LOOP_IDLE : AVIC_MSTP_LOOP_OK;
}

avic_mstp_event_loop_status avic_mstp_event_loop_on_timer_tick(
    avic_mstp_event_loop *loop, uint64_t now_ms)
{
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    avic_mstp_mac_state previous_state;
    if (loop == NULL || !loop->initialized || loop->serial == NULL)
        return AVIC_MSTP_LOOP_INVALID_ARGUMENT;
    if (loop->stop_requested || loop->stopped)
        return AVIC_MSTP_LOOP_STOPPED;
    loop->current_event_time_ms = now_ms;

    if (loop->bridge.parser.state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST &&
        elapsed_ms(now_ms, loop->last_rx_byte_ms) >=
            loop->inter_octet_timeout_ms) {
        avic_mstp_rx_parser_abort_partial(&loop->bridge.parser);
        loop->last_status = apply_invalid_frame(loop, now_ms);
        if (loop->last_status != AVIC_MSTP_LOOP_OK)
            return loop->last_status;
    }

    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    input.silence_ms = elapsed_ms(now_ms, loop->last_bus_activity_ms);
    input.event_count = loop->event_count;
    input.request_elapsed_ms = elapsed_ms(now_ms, loop->state_entered_ms);
    previous_state = loop->bridge.fsm.state;
    if (!avic_mstp_fsm_step(&loop->bridge.fsm, &input, &output))
        return AVIC_MSTP_LOOP_FSM_FAILED;
    if (output.state_changed) loop->state_entered_ms = now_ms;
    if (previous_state == AVIC_MSTP_MAC_IDLE &&
        output.next_state == AVIC_MSTP_MAC_NO_TOKEN)
        loop->event_count = 0u;

    loop->last_status = dispatch_action(loop, &output, now_ms);
    return loop->last_status;
}

uint64_t avic_mstp_event_loop_next_deadline_ms(
    const avic_mstp_event_loop *loop)
{
    uint64_t deadline = 0u;
    uint64_t candidate;
    uint32_t timeout_ms = 0u;
    if (loop == NULL || !loop->initialized || loop->stopped ||
        loop->stop_requested)
        return 0u;

    if (loop->bridge.parser.state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST) {
        candidate = loop->last_rx_byte_ms +
                    (uint64_t)loop->inter_octet_timeout_ms;
        if (candidate < loop->last_rx_byte_ms) candidate = UINT64_MAX;
        deadline = candidate;
    }

    switch (loop->bridge.fsm.state) {
    case AVIC_MSTP_MAC_IDLE:
        timeout_ms = loop->bridge.fsm.timing.no_token_timeout_ms;
        candidate = loop->last_bus_activity_ms + (uint64_t)timeout_ms;
        break;
    case AVIC_MSTP_MAC_WAIT_FOR_REPLY:
        timeout_ms = loop->bridge.fsm.timing.reply_timeout_ms;
        candidate = loop->last_bus_activity_ms + (uint64_t)timeout_ms;
        break;
    case AVIC_MSTP_MAC_PASS_TOKEN:
        timeout_ms = loop->bridge.fsm.timing.usage_timeout_ms;
        candidate = loop->last_bus_activity_ms + (uint64_t)timeout_ms;
        break;
    case AVIC_MSTP_MAC_NO_TOKEN:
        timeout_ms = avic_mstp_mac_token_slot_start_ms(
            &loop->bridge.fsm.timing);
        candidate = loop->last_bus_activity_ms + (uint64_t)timeout_ms;
        break;
    case AVIC_MSTP_MAC_POLL_FOR_MASTER:
        timeout_ms = loop->bridge.fsm.timing.usage_timeout_ms;
        candidate = loop->last_bus_activity_ms + (uint64_t)timeout_ms;
        break;
    case AVIC_MSTP_MAC_ANSWER_DATA_REQUEST:
        timeout_ms = loop->bridge.fsm.timing.reply_delay_ms;
        candidate = loop->state_entered_ms + (uint64_t)timeout_ms;
        break;
    case AVIC_MSTP_MAC_USE_TOKEN:
    case AVIC_MSTP_MAC_DONE_WITH_TOKEN:
        candidate = loop->state_entered_ms;
        break;
    default:
        candidate = 0u;
        break;
    }
    if (timeout_ms != 0u || loop->bridge.fsm.state == AVIC_MSTP_MAC_USE_TOKEN ||
        loop->bridge.fsm.state == AVIC_MSTP_MAC_DONE_WITH_TOKEN) {
        if (candidate < loop->state_entered_ms && timeout_ms != 0u)
            candidate = UINT64_MAX;
        if (deadline == 0u || candidate < deadline) deadline = candidate;
    }
    return deadline;
}

avic_mstp_event_loop_status avic_mstp_event_loop_step(
    avic_mstp_event_loop *loop, uint32_t wait_ms)
{
    uint64_t started = 0u;
    uint64_t now = 0u;
    bool received_any = false;
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    avic_mstp_mac_state previous_state;

    if (loop == NULL || !loop->initialized || loop->serial == NULL ||
        wait_ms == 0u || wait_ms > (uint32_t)INT_MAX)
        return AVIC_MSTP_LOOP_INVALID_ARGUMENT;
    if (loop->stop_requested) {
        loop->stopped = true;
        return AVIC_MSTP_LOOP_STOPPED;
    }
    if (!monotonic_ms(&started)) return AVIC_MSTP_LOOP_CLOCK_FAILED;

    /*
     * Read one octet per HAL call. This lets the loop observe a real idle
     * interval between successive UART reads instead of losing it inside a
     * large buffered read. The complete iteration remains wait_ms-bounded.
     */
    for (;;) {
        uint8_t byte = 0u;
        uint32_t remaining;
        uint32_t read_timeout;
        long count;
        uint64_t bad_before;

        if (!monotonic_ms(&now)) return AVIC_MSTP_LOOP_CLOCK_FAILED;
        remaining = elapsed_ms(now, started);
        if (remaining >= wait_ms) break;
        remaining = wait_ms - remaining;
        read_timeout = remaining;

        if (loop->bridge.parser.state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST) {
            uint32_t gap = elapsed_ms(now, loop->last_rx_byte_ms);
            if (gap >= loop->inter_octet_timeout_ms) {
                avic_mstp_rx_parser_abort_partial(&loop->bridge.parser);
                loop->last_status = apply_invalid_frame(loop, now);
                if (loop->last_status != AVIC_MSTP_LOOP_OK)
                    return loop->last_status;
            } else {
                uint32_t until_abort = loop->inter_octet_timeout_ms - gap;
                if (until_abort < read_timeout) read_timeout = until_abort;
            }
        }

        if (read_timeout == 0u) break;
        count = avic_mstp_serial_read(loop->serial, &byte, 1u,
                                      (int)read_timeout);
        if (count < 0) {
            if (errno == ETIMEDOUT || errno == EAGAIN ||
                errno == EWOULDBLOCK || errno == EINTR)
                break;
            return AVIC_MSTP_LOOP_SERIAL_FAILED;
        }
        if (count == 0) break;
        if (!monotonic_ms(&now)) return AVIC_MSTP_LOOP_CLOCK_FAILED;

        if (loop->bridge.parser.state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST &&
            elapsed_ms(now, loop->last_rx_byte_ms) >= loop->inter_octet_timeout_ms) {
            avic_mstp_rx_parser_abort_partial(&loop->bridge.parser);
            loop->last_status = apply_invalid_frame(loop, now);
            if (loop->last_status != AVIC_MSTP_LOOP_OK)
                return loop->last_status;
        }

        received_any = true;
        loop->last_bus_activity_ms = now;
        loop->last_rx_byte_ms = now;
        if (loop->event_count < UINT16_MAX) ++loop->event_count;

        bad_before = loop->bridge.parser.bad_header_crc +
                     loop->bridge.parser.bad_data_crc +
                     loop->bridge.parser.malformed_frames;
        {
            avic_mstp_fsm_input frame_context;
            memset(&frame_context, 0, sizeof(frame_context));
            frame_context.frame_type = AVIC_MSTP_FSM_UNKNOWN;
            frame_context.event_count = loop->event_count;
            loop->last_status = AVIC_MSTP_LOOP_OK;
            loop->current_event_time_ms = now;
            (void)avic_mstp_rx_fsm_bridge_feed(
                &loop->bridge, &byte, 1u, &frame_context,
                on_decoded_frame, loop);
        }
        if (loop->last_status != AVIC_MSTP_LOOP_OK) return loop->last_status;
        if (loop->bridge.parser.bad_header_crc +
                loop->bridge.parser.bad_data_crc +
                loop->bridge.parser.malformed_frames > bad_before) {
            loop->last_status = apply_invalid_frame(loop, now);
            if (loop->last_status != AVIC_MSTP_LOOP_OK)
                return loop->last_status;
        }
    }

    if (!monotonic_ms(&now)) return AVIC_MSTP_LOOP_CLOCK_FAILED;
    if (loop->bridge.parser.state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST &&
        elapsed_ms(now, loop->last_rx_byte_ms) >= loop->inter_octet_timeout_ms) {
        avic_mstp_rx_parser_abort_partial(&loop->bridge.parser);
        loop->last_status = apply_invalid_frame(loop, now);
        if (loop->last_status != AVIC_MSTP_LOOP_OK) return loop->last_status;
    }

    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    input.silence_ms = elapsed_ms(now, loop->last_bus_activity_ms);
    input.event_count = loop->event_count;
    previous_state = loop->bridge.fsm.state;
    if (!avic_mstp_fsm_step(&loop->bridge.fsm, &input, &output))
        return AVIC_MSTP_LOOP_FSM_FAILED;

    if (previous_state == AVIC_MSTP_MAC_IDLE &&
        output.next_state == AVIC_MSTP_MAC_NO_TOKEN)
        loop->event_count = 0u;

    loop->last_status = dispatch_action(loop, &output, now);
    if (loop->last_status != AVIC_MSTP_LOOP_OK) return loop->last_status;
    return received_any ? AVIC_MSTP_LOOP_OK : AVIC_MSTP_LOOP_IDLE;
}

void avic_mstp_event_loop_request_stop(avic_mstp_event_loop *loop)
{
    if (loop != NULL) loop->stop_requested = true;
}

void avic_mstp_event_loop_finish(avic_mstp_event_loop *loop)
{
    if (loop == NULL) return;
    avic_mstp_rx_parser_abort_partial(&loop->bridge.parser);
    loop->serial = NULL;
    loop->initialized = false;
    loop->stopped = true;
}
