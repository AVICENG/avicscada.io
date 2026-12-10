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
    avic_mstp_fsm_output action;
    avic_mstp_frame decoded;
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    uint8_t storage[AVIC_MSTP_MAX_DATA_LENGTH];
    const uint8_t payload[] = {0x01u, 0x02u, 0xA5u};
    size_t length = 99u;

    memset(&action, 0, sizeof(action));
    action.source_address = 5u;
    action.destination_address = 9u;
    action.action = AVIC_MSTP_FSM_ACTION_SEND_TOKEN;
    action.outbound_frame_type = AVIC_MSTP_FSM_TOKEN;
    if (!check("encode_token",
        avic_mstp_tx_encode_action(&action, NULL, 0u, wire, sizeof(wire),
                                   &length) == AVIC_MSTP_TX_OK &&
        length > 0u &&
        avic_mstp_frame_decode(wire, length, &decoded, storage,
                               sizeof(storage)) == AVIC_MSTP_FRAME_OK &&
        decoded.type == AVIC_MSTP_FRAME_TOKEN &&
        decoded.source == 5u && decoded.destination == 9u &&
        decoded.data_length == 0u)) return 1;

    action.action = AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME;
    action.outbound_frame_type = AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
    length = 99u;
    if (!check("queued_payload_required",
        avic_mstp_tx_encode_action(&action, NULL, 0u, wire, sizeof(wire),
                                   &length) == AVIC_MSTP_TX_PAYLOAD_REQUIRED &&
        length == 0u)) return 1;
    if (!check("queued_payload_encoded",
        avic_mstp_tx_encode_action(&action, payload, sizeof(payload), wire,
                                   sizeof(wire), &length) == AVIC_MSTP_TX_OK &&
        avic_mstp_frame_decode(wire, length, &decoded, storage,
                               sizeof(storage)) == AVIC_MSTP_FRAME_OK &&
        decoded.type == AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY &&
        decoded.data_length == sizeof(payload) &&
        memcmp(decoded.data, payload, sizeof(payload)) == 0)) return 1;

    action.action = AVIC_MSTP_FSM_ACTION_SEND_REPLY_POSTPONED;
    action.outbound_frame_type = AVIC_MSTP_FSM_REPLY_POSTPONED;
    if (!check("reply_postponed_control_frame",
        avic_mstp_tx_encode_action(&action, NULL, 0u, wire, sizeof(wire),
                                   &length) == AVIC_MSTP_TX_OK)) return 1;

    action.destination_address = 254u;
    if (!check("reserved_destination_rejected",
        avic_mstp_tx_encode_action(&action, NULL, 0u, wire, sizeof(wire),
                                   &length) == AVIC_MSTP_TX_INVALID_METADATA)) return 1;

    action.action = AVIC_MSTP_FSM_ACTION_DELIVER_FRAME;
    if (!check("non_tx_action_has_no_frame",
        avic_mstp_tx_encode_action(&action, NULL, 0u, wire, sizeof(wire),
                                   &length) == AVIC_MSTP_TX_NO_FRAME)) return 1;

    puts("bacnet_mstp_tx_action_tests=passed");
    return 0;
}
