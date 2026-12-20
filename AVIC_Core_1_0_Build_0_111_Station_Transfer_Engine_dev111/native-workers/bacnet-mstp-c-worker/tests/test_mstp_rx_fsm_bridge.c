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

    if (!check("poll_bridge_init",
        avic_mstp_rx_fsm_bridge_init(&poll_bridge, 5u, 127u, 4u, 35u) ==
        AVIC_MSTP_MAC_OK)) return 1;
    {
        capture poll_result;
        avic_mstp_fsm_input poll_context = context;
        avic_mstp_frame tx_decoded;
        uint8_t tx_storage[AVIC_MSTP_MAX_DATA_LENGTH];
        size_t tx_length = 0u;
        memset(&poll_result, 0, sizeof(poll_result));
        length = encode(wire, AVIC_MSTP_FRAME_POLL_FOR_MASTER, 5u, 9u);
        if (!check("poll_fixture", length > 0u &&
            avic_mstp_rx_fsm_bridge_feed(&poll_bridge, wire, length,
                &poll_context, on_transition, &poll_result) == 1u &&
            poll_result.count == 1u &&
            poll_result.action == AVIC_MSTP_FSM_ACTION_SEND_REPLY_TO_POLL &&
            poll_bridge.fsm.state == AVIC_MSTP_MAC_IDLE)) return 1;
        {
            avic_mstp_fsm_output tx_action;
            memset(&tx_action, 0, sizeof(tx_action));
            tx_action.action = poll_result.action;
            tx_action.outbound_frame_type = AVIC_MSTP_FSM_REPLY_TO_POLL;
            tx_action.source_address = 5u;
            tx_action.destination_address = poll_result.source;
            if (!check("fsm_poll_reply_encoded",
                avic_mstp_tx_encode_action(&tx_action, NULL, 0u, wire,
                    sizeof(wire), &tx_length) == AVIC_MSTP_TX_OK &&
                avic_mstp_frame_decode(wire, tx_length, &tx_decoded,
                    tx_storage, sizeof(tx_storage)) == AVIC_MSTP_FRAME_OK &&
                tx_decoded.type == AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER &&
                tx_decoded.source == 5u && tx_decoded.destination == 9u))
                return 1;
        }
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
