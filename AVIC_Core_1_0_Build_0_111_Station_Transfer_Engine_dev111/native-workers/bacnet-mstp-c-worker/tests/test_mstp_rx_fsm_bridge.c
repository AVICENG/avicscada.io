#include "mstp_rx_fsm_bridge.h"
#include "mstp_tx_action.h"

#include <stdio.h>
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
    avic_mstp_rx_fsm_bridge poll_bridge;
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
            avic_mstp_rx_fsm_bridge_feed(&fragmented_bridge, wire, split,
                &context, on_transition, &fragmented_result) == 0u &&
            fragmented_result.count == 0u &&
            fragmented_bridge.fsm.state == AVIC_MSTP_MAC_IDLE)) return 1;
        if (!check("fragmented_frame_completes_once",
            avic_mstp_rx_fsm_bridge_feed(&fragmented_bridge, wire + split,
                length - split, &context, on_transition,
                &fragmented_result) == 1u &&
            fragmented_result.count == 1u &&
            fragmented_result.next_state == AVIC_MSTP_MAC_USE_TOKEN &&
            fragmented_bridge.transitions_ok == 1u)) return 1;
    }

    /* A CRC-invalid frame is counted by the parser and must not reach/mutate FSM. */
    before = bridge.fsm;
    wire[7] ^= 0x01u;
    if (!check("bad_crc_never_reaches_fsm",
        avic_mstp_rx_fsm_bridge_feed(&bridge, wire, length, &context,
                                    on_transition, &result) == 0u &&
        memcmp(&bridge.fsm, &before, sizeof(before)) == 0 &&
        result.count == 1u && bridge.transitions_ok == 1u &&
        bridge.parser.bad_header_crc == 1u)) return 1;

    if (!check("null_arguments_fail_closed",
        avic_mstp_rx_fsm_bridge_feed(NULL, wire, length, &context,
                                     on_transition, &result) == 0u &&
        avic_mstp_rx_fsm_bridge_feed(&bridge, wire, length, NULL,
                                     on_transition, &result) == 0u)) return 1;

    puts("bacnet_mstp_rx_fsm_bridge_tests=passed");
    return 0;
}
