#include "mstp_tx_action.h"

#include <stdio.h>
#include <string.h>

static int check(const char *name, int ok)
{
    if (!ok) fprintf(stderr, "%s: failed\n", name);
    return ok;
}

int main(void)
{
    avic_mstp_fsm fsm;
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    avic_mstp_frame decoded;
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    uint8_t storage[AVIC_MSTP_MAX_DATA_LENGTH];
    const uint8_t payload[] = {0x01u, 0x02u, 0xA5u, 0x5Au};
    size_t wire_length = 0u;

    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!check("fsm_init",
        avic_mstp_fsm_init(&fsm, 5u, 127u, 4u, 35u) == AVIC_MSTP_MAC_OK))
        return 1;

    if (!check("initialize_to_idle",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_IDLE))
        return 1;

    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_TOKEN;
    if (!check("receive_token",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_USE_TOKEN &&
        output.action == AVIC_MSTP_FSM_ACTION_NONE))
        return 1;

    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    input.queued_frame_available = true;
    input.queued_frame_expects_reply = true;
    input.queued_frame_type = AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
    input.queued_destination_address = 9u;
    if (!check("schedule_queued_request",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.action == AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME &&
        output.next_state == AVIC_MSTP_MAC_WAIT_FOR_REPLY &&
        output.source_address == 5u && output.destination_address == 9u &&
        output.outbound_frame_type == AVIC_MSTP_FSM_DATA_EXPECTING_REPLY))
        return 1;

    if (!check("fsm_action_encoded_to_wire",
        avic_mstp_tx_encode_action(&output, payload, sizeof(payload), wire,
                                   sizeof(wire), &wire_length) == AVIC_MSTP_TX_OK &&
        wire_length > 0u))
        return 1;

    if (!check("wire_decodes_to_expected_request",
        avic_mstp_frame_decode(wire, wire_length, &decoded, storage,
                               sizeof(storage)) == AVIC_MSTP_FRAME_OK &&
        decoded.type == AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY &&
        decoded.source == 5u && decoded.destination == 9u &&
        decoded.data_length == sizeof(payload) &&
        memcmp(decoded.data, payload, sizeof(payload)) == 0))
        return 1;

    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    if (!check("matching_reply_completes_request",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.action == AVIC_MSTP_FSM_ACTION_DELIVER_FRAME &&
        output.next_state == AVIC_MSTP_MAC_DONE_WITH_TOKEN))
        return 1;

    /* A valid-looking response from a different station must not complete
       the outstanding request addressed to station 9. */
    if (!check("spoof_fsm_init",
        avic_mstp_fsm_init(&fsm, 5u, 127u, 4u, 35u) == AVIC_MSTP_MAC_OK))
        return 1;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!check("spoof_initialize_to_idle",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_IDLE))
        return 1;
    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_TOKEN;
    if (!check("spoof_receive_token",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_USE_TOKEN))
        return 1;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    input.queued_frame_available = true;
    input.queued_frame_expects_reply = true;
    input.queued_frame_type = AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
    input.queued_destination_address = 9u;
    if (!check("spoof_schedule_request",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_WAIT_FOR_REPLY))
        return 1;
    memset(&input, 0, sizeof(input));
    input.received_valid_frame = true;
    input.source_address = 10u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
    if (!check("reply_from_wrong_station_rejected",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.action == AVIC_MSTP_FSM_ACTION_DROP_TOKEN &&
        output.next_state == AVIC_MSTP_MAC_IDLE))
        return 1;

    /* A reply from the expected station with the wrong response type
       must not satisfy a confirmed DATA_EXPECTING_REPLY transaction. */
    if (!check("wrong_type_fsm_init",
        avic_mstp_fsm_init(&fsm, 5u, 127u, 4u, 35u) == AVIC_MSTP_MAC_OK))
        return 1;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!check("wrong_type_initialize",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_IDLE))
        return 1;
    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_TOKEN;
    if (!check("wrong_type_receive_token",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_USE_TOKEN))
        return 1;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    input.queued_frame_available = true;
    input.queued_frame_expects_reply = true;
    input.queued_frame_type = AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
    input.queued_destination_address = 9u;
    if (!check("wrong_type_schedule_request",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_WAIT_FOR_REPLY))
        return 1;
    memset(&input, 0, sizeof(input));
    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_TEST_RESPONSE;
    if (!check("wrong_reply_type_rejected",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.action == AVIC_MSTP_FSM_ACTION_DROP_TOKEN &&
        output.next_state == AVIC_MSTP_MAC_IDLE))
        return 1;

    /* REPLY_POSTPONED is a valid response from the expected station;
       it must be delivered without being mistaken for a mismatched reply. */
    if (!check("postponed_fsm_init",
        avic_mstp_fsm_init(&fsm, 5u, 127u, 4u, 35u) == AVIC_MSTP_MAC_OK))
        return 1;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!check("postponed_initialize",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_IDLE))
        return 1;
    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_TOKEN;
    if (!check("postponed_receive_token",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_USE_TOKEN))
        return 1;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    input.queued_frame_available = true;
    input.queued_frame_expects_reply = true;
    input.queued_frame_type = AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
    input.queued_destination_address = 9u;
    if (!check("postponed_schedule_request",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.next_state == AVIC_MSTP_MAC_WAIT_FOR_REPLY))
        return 1;
    memset(&input, 0, sizeof(input));
    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_REPLY_POSTPONED;
    if (!check("matching_reply_postponed_is_delivered",
        avic_mstp_fsm_step(&fsm, &input, &output) &&
        output.action == AVIC_MSTP_FSM_ACTION_DELIVER_FRAME &&
        output.next_state == AVIC_MSTP_MAC_DONE_WITH_TOKEN))
        return 1;

    puts("bacnet_mstp_mac_tx_cycle_tests=passed");
    return 0;
}
