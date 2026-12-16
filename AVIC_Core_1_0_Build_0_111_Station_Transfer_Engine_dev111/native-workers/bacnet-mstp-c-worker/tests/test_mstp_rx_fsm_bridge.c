#include "mstp_rx_fsm_bridge.h"
#include "mstp_tx_action.h"

#include <stdio.h>
#include <stdint.h>
#include <string.h>

typedef struct capture {
    unsigned count;
    avic_mstp_fsm_action action;
    avic_mstp_mac_state next_state;
    uint8_t source;
    uint8_t destination;
    uint8_t tx_source;
    uint8_t tx_destination;
    avic_mstp_fsm_frame_type tx_type;
} capture;

static void on_transition(const avic_mstp_frame *frame,
                          const avic_mstp_fsm_output *output,
                          void *context)
{
    capture *result = (capture *)context;
    ++result->count;
    result->action = output->action;
    result->next_state = output->next_state;
    result->source = frame->source;
    result->destination = frame->destination;
    result->tx_source = output->source_address;
    result->tx_destination = output->destination_address;
    result->tx_type = output->outbound_frame_type;
}

static void on_tick(const avic_mstp_fsm_output *output, void *context)
{
    capture *result = (capture *)context;
    ++result->count;
    result->action = output->action;
    result->next_state = output->next_state;
    result->tx_source = output->source_address;
    result->tx_destination = output->destination_address;
    result->tx_type = output->outbound_frame_type;
}

static int check(const char *name, int condition)
{
    if (!condition) fprintf(stderr, "%s: failed\n", name);
    return condition;
}

static size_t encode(uint8_t *wire, avic_mstp_frame_type type,
                     uint8_t destination, uint8_t source)
{
    avic_mstp_frame frame = {type, destination, source, 0u, NULL};
    size_t length = 0u;
    if (avic_mstp_frame_encode(&frame, wire, AVIC_MSTP_MAX_FRAME_LENGTH,
                               &length) != AVIC_MSTP_FRAME_OK) return 0u;
    return length;
}

int main(void)
{
    avic_mstp_rx_fsm_bridge bridge;
    avic_mstp_rx_fsm_bridge fragmented_bridge;
    avic_mstp_fsm_input context;
    avic_mstp_fsm before;
    capture result;
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    size_t length;

    memset(&context, 0, sizeof(context));
    context.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    memset(&result, 0, sizeof(result));
    if (!check("bridge_init",
        avic_mstp_rx_fsm_bridge_init(&bridge, 5u, 127u, 4u, 35u) ==
        AVIC_MSTP_MAC_OK && bridge.fsm.state == AVIC_MSTP_MAC_IDLE)) return 1;

    length = encode(wire, AVIC_MSTP_FRAME_TOKEN, 5u, 9u);
    if (!check("token_fixture", length > 0u)) return 1;
    if (!check("rx_parser_to_fsm_token",
        avic_mstp_rx_fsm_bridge_feed(&bridge, wire, length, &context,
                                     on_transition, &result) == 1u &&
        result.count == 1u && result.action == AVIC_MSTP_FSM_ACTION_NONE &&
        result.next_state == AVIC_MSTP_MAC_USE_TOKEN &&
        result.source == 9u && result.destination == 5u &&
        bridge.transitions_ok == 1u && bridge.transitions_rejected == 0u)) return 1;

    if (!check("fragmented_bridge_init",
        avic_mstp_rx_fsm_bridge_init(&fragmented_bridge, 5u, 127u, 4u, 35u) ==
        AVIC_MSTP_MAC_OK)) return 1;
    {
        capture fragmented_result;
        size_t split = length / 2u;
        memset(&fragmented_result, 0, sizeof(fragmented_result));
        if (!check("fragmented_frame_waits_for_completion",
            avic_mstp_rx_fsm_bridge_feed_at(&fragmented_bridge, wire, split,
                100u, &context, on_transition, &fragmented_result) == 0u &&
            fragmented_result.count == 0u &&
            fragmented_bridge.fsm.state == AVIC_MSTP_MAC_IDLE)) return 1;
        {
            uint32_t silence = UINT32_MAX;
            uint32_t request_elapsed = UINT32_MAX;
            if (!check("partial_rx_octets_reset_silence_clock",
                avic_mstp_clock_snapshot(&fragmented_bridge.clock, 100u,
                    &silence, &request_elapsed) == AVIC_MSTP_CLOCK_OK &&
                silence == 0u && request_elapsed == 0u)) return 1;
        }
        if (!check("fragmented_frame_completes_once",
            avic_mstp_rx_fsm_bridge_feed(&fragmented_bridge, wire + split,
                length - split, &context, on_transition,
                &fragmented_result) == 1u &&
            fragmented_result.count == 1u &&
            fragmented_result.next_state == AVIC_MSTP_MAC_USE_TOKEN &&
            fragmented_bridge.transitions_ok == 1u)) return 1;
    }

    /* End-to-end control path: validated RX Poll-For-Master -> FSM reply action -> TX encoder. */
    {
        avic_mstp_rx_fsm_bridge control_bridge;
        avic_mstp_fsm_input control_context;
        capture control_result;
        avic_mstp_fsm_output tx_action;
        avic_mstp_frame decoded;
        uint8_t tx_wire[AVIC_MSTP_MAX_FRAME_LENGTH];
        uint8_t tx_storage[AVIC_MSTP_MAX_DATA_LENGTH];
        size_t tx_length = 0u;
        memset(&control_context, 0, sizeof(control_context));
        control_context.frame_type = AVIC_MSTP_FSM_UNKNOWN;
        memset(&control_result, 0, sizeof(control_result));
        if (!check("control_bridge_init",
            avic_mstp_rx_fsm_bridge_init(&control_bridge, 5u, 127u, 4u, 35u) ==
            AVIC_MSTP_MAC_OK)) return 1;
        length = encode(wire, AVIC_MSTP_FRAME_POLL_FOR_MASTER, 5u, 9u);
        if (!check("poll_for_master_fixture", length > 0u)) return 1;
        if (!check("rx_to_fsm_poll_reply",
            avic_mstp_rx_fsm_bridge_feed(&control_bridge, wire, length,
                &control_context, on_transition, &control_result) == 1u &&
            control_result.action == AVIC_MSTP_FSM_ACTION_SEND_REPLY_TO_POLL &&
            control_result.next_state == AVIC_MSTP_MAC_IDLE &&
            control_result.tx_source == 5u &&
            control_result.tx_destination == 9u &&
            control_result.tx_type == AVIC_MSTP_FSM_REPLY_TO_POLL)) return 1;
        memset(&tx_action, 0, sizeof(tx_action));
        tx_action.action = control_result.action;
        tx_action.source_address = control_result.tx_source;
        tx_action.destination_address = control_result.tx_destination;
        tx_action.outbound_frame_type = control_result.tx_type;
        if (!check("fsm_action_to_tx_frame",
            avic_mstp_tx_encode_action(&tx_action, NULL, 0u, tx_wire,
                sizeof(tx_wire), &tx_length) == AVIC_MSTP_TX_OK &&
            avic_mstp_frame_decode(tx_wire, tx_length, &decoded, tx_storage,
                sizeof(tx_storage)) == AVIC_MSTP_FRAME_OK &&
            decoded.type == AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER &&
            decoded.source == 5u && decoded.destination == 9u &&
            decoded.data_length == 0u)) return 1;
    }

    /* Monotonic clock drives MAC recovery without requiring an RX frame. */
    {
        avic_mstp_rx_fsm_bridge timed_bridge;
        avic_mstp_fsm_input tick_context;
        capture tick_result;
        memset(&tick_context, 0, sizeof(tick_context));
        tick_context.frame_type = AVIC_MSTP_FSM_UNKNOWN;
        memset(&tick_result, 0, sizeof(tick_result));
        if (!check("timed_bridge_init",
            avic_mstp_rx_fsm_bridge_init_at(&timed_bridge, 5u, 127u, 4u, 35u, 1000u) ==
            AVIC_MSTP_MAC_OK)) return 1;
        if (!check("idle_timer_tick_enters_no_token",
            avic_mstp_rx_fsm_bridge_tick_at(&timed_bridge, 1550u, &tick_context,
                on_tick, &tick_result) &&
            tick_result.count == 1u &&
            tick_result.next_state == AVIC_MSTP_MAC_NO_TOKEN)) return 1;
        if (!check("monotonic_regression_rejected",
            !avic_mstp_rx_fsm_bridge_tick_at(&timed_bridge, 1549u, &tick_context,
                on_tick, &tick_result))) return 1;
        if (!check("request_clock_start_and_clear",
            avic_mstp_rx_fsm_bridge_request_started_at(&timed_bridge, 1550u) ==
                AVIC_MSTP_CLOCK_OK &&
            avic_mstp_rx_fsm_bridge_request_cleared(&timed_bridge) ==
                AVIC_MSTP_CLOCK_OK)) return 1;
    }

    /* Niagara MAC recovery scans every possible master address using timer
       ticks alone; no RX frame is required to advance the PFM scan. */
    {
        avic_mstp_rx_fsm_bridge scan_bridge;
        avic_mstp_fsm_input scan_context;
        capture scan_result;
        uint64_t now = 0u;
        unsigned probes = 0u;
        memset(&scan_context, 0, sizeof(scan_context));
        scan_context.frame_type = AVIC_MSTP_FSM_UNKNOWN;
        memset(&scan_result, 0, sizeof(scan_result));
        if (!check("pfm_scan_bridge_init",
            avic_mstp_rx_fsm_bridge_init_at(&scan_bridge, 5u, 127u, 4u, 35u, now) ==
                AVIC_MSTP_MAC_OK)) return 1;
        now = 550u;
        if (!check("idle_timer_enters_no_token",
            avic_mstp_rx_fsm_bridge_tick_at(&scan_bridge, now, &scan_context,
                on_tick, &scan_result) &&
            scan_result.action == AVIC_MSTP_FSM_ACTION_NONE &&
            scan_result.next_state == AVIC_MSTP_MAC_NO_TOKEN)) return 1;
        /* Tno_token + Tslot * stationAddress = 500 + 10 * 5 = 550;
           the FSM enters NO_TOKEN on the first tick at 550 ms. Its slot
           [550, 560) is already open on the second tick at the same time. */
        now = 550u;
        if (!check("no_token_slot_starts_first_probe",
            avic_mstp_rx_fsm_bridge_tick_at(&scan_bridge, now, &scan_context,
                on_tick, &scan_result) &&
            scan_result.action == AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER &&
            scan_result.tx_destination == 6u &&
            scan_result.next_state == AVIC_MSTP_MAC_POLL_FOR_MASTER)) return 1;
        while (scan_bridge.fsm.state == AVIC_MSTP_MAC_POLL_FOR_MASTER &&
               probes < 127u) {
            now += 35u;
            if (!check("pfm_timeout_advances_scan_without_rx",
                avic_mstp_rx_fsm_bridge_tick_at(&scan_bridge, now, &scan_context,
                    on_tick, &scan_result))) return 1;
            ++probes;
        }
        if (!check("full_pfm_scan_finds_sole_master",
            probes == 127u && scan_bridge.fsm.sole_master &&
            scan_bridge.fsm.state == AVIC_MSTP_MAC_USE_TOKEN)) return 1;
    }

    /* A CRC-invalid frame is counted by the parser and must not reach/mutate FSM. */
    before = bridge.fsm;
    wire[7] ^= 0x01u;
    if (!check("bad_crc_never_reaches_fsm",
        avic_mstp_rx_fsm_bridge_feed_at(&bridge, wire, length, 200u,
            &context, on_transition, &result) == 0u &&
        memcmp(&bridge.fsm, &before, sizeof(before)) == 0 &&
        result.count == 1u && bridge.transitions_ok == 1u &&
        bridge.parser.bad_header_crc == 1u)) return 1;
    {
        uint32_t silence = UINT32_MAX;
        uint32_t request_elapsed = UINT32_MAX;
        if (!check("crc_invalid_rx_still_resets_physical_silence",
            avic_mstp_clock_snapshot(&bridge.clock, 200u,
                &silence, &request_elapsed) == AVIC_MSTP_CLOCK_OK &&
            silence == 0u)) return 1;
    }

    if (!check("null_arguments_fail_closed",
        avic_mstp_rx_fsm_bridge_feed(NULL, wire, length, &context,
                                     on_transition, &result) == 0u &&
        avic_mstp_rx_fsm_bridge_feed(&bridge, wire, length, NULL,
                                     on_transition, &result) == 0u)) return 1;

    puts("bacnet_mstp_rx_fsm_bridge_tests=passed");
    return 0;
}
