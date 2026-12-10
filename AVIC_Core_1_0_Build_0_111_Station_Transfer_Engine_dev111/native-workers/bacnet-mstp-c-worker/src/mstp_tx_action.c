#include "mstp_tx_action.h"

#include <string.h>

static bool map_type(avic_mstp_fsm_frame_type source,
                     avic_mstp_frame_type *destination)
{
    if (destination == NULL) return false;
    switch (source) {
    case AVIC_MSTP_FSM_TOKEN: *destination = AVIC_MSTP_FRAME_TOKEN; return true;
    case AVIC_MSTP_FSM_POLL_FOR_MASTER: *destination = AVIC_MSTP_FRAME_POLL_FOR_MASTER; return true;
    case AVIC_MSTP_FSM_REPLY_TO_POLL: *destination = AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER; return true;
    case AVIC_MSTP_FSM_TEST_REQUEST: *destination = AVIC_MSTP_FRAME_TEST_REQUEST; return true;
    case AVIC_MSTP_FSM_TEST_RESPONSE: *destination = AVIC_MSTP_FRAME_TEST_RESPONSE; return true;
    case AVIC_MSTP_FSM_DATA_EXPECTING_REPLY: *destination = AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY; return true;
    case AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY: *destination = AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY; return true;
    case AVIC_MSTP_FSM_REPLY_POSTPONED: *destination = AVIC_MSTP_FRAME_REPLY_POSTPONED; return true;
    default: return false;
    }
}

avic_mstp_tx_status avic_mstp_tx_encode_action(
    const avic_mstp_fsm_output *action,
    const uint8_t *payload,
    size_t payload_length,
    uint8_t *wire,
    size_t wire_capacity,
    size_t *wire_length)
{
    avic_mstp_frame frame;
    avic_mstp_frame_status status;
    bool payload_action;

    if (wire_length != NULL) *wire_length = 0u;
    if (action == NULL || wire == NULL || wire_length == NULL ||
        (payload == NULL && payload_length != 0u))
        return AVIC_MSTP_TX_NULL_ARGUMENT;

    if (action->action == AVIC_MSTP_FSM_ACTION_NONE ||
        action->action == AVIC_MSTP_FSM_ACTION_DELIVER_FRAME ||
        action->action == AVIC_MSTP_FSM_ACTION_REQUEST_FAILED ||
        action->action == AVIC_MSTP_FSM_ACTION_DROP_TOKEN)
        return AVIC_MSTP_TX_NO_FRAME;

    switch (action->action) {
    case AVIC_MSTP_FSM_ACTION_SEND_TOKEN:
        if (action->outbound_frame_type != AVIC_MSTP_FSM_TOKEN)
            return AVIC_MSTP_TX_INVALID_METADATA;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_POLL_FOR_MASTER:
        if (action->outbound_frame_type != AVIC_MSTP_FSM_POLL_FOR_MASTER)
            return AVIC_MSTP_TX_INVALID_METADATA;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_REPLY_TO_POLL:
        if (action->outbound_frame_type != AVIC_MSTP_FSM_REPLY_TO_POLL)
            return AVIC_MSTP_TX_INVALID_METADATA;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME:
        if (action->outbound_frame_type != AVIC_MSTP_FSM_TEST_REQUEST &&
            action->outbound_frame_type != AVIC_MSTP_FSM_TEST_RESPONSE &&
            action->outbound_frame_type != AVIC_MSTP_FSM_DATA_EXPECTING_REPLY &&
            action->outbound_frame_type != AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY)
            return AVIC_MSTP_TX_INVALID_METADATA;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_REPLY:
        if (action->outbound_frame_type != AVIC_MSTP_FSM_TEST_RESPONSE &&
            action->outbound_frame_type != AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY)
            return AVIC_MSTP_TX_INVALID_METADATA;
        break;
    case AVIC_MSTP_FSM_ACTION_SEND_REPLY_POSTPONED:
        if (action->outbound_frame_type != AVIC_MSTP_FSM_REPLY_POSTPONED)
            return AVIC_MSTP_TX_INVALID_METADATA;
        break;
    default:
        return AVIC_MSTP_TX_UNSUPPORTED_ACTION;
    }

    payload_action = action->action == AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME ||
                     action->action == AVIC_MSTP_FSM_ACTION_SEND_REPLY;
    if (payload_action && payload == NULL)
        return AVIC_MSTP_TX_PAYLOAD_REQUIRED;
    if (!payload_action && payload_length != 0u)
        return AVIC_MSTP_TX_INVALID_METADATA;
    if (payload_length > AVIC_MSTP_MAX_DATA_LENGTH)
        return AVIC_MSTP_TX_INVALID_METADATA;

    if (!map_type(action->outbound_frame_type, &frame.type))
        return AVIC_MSTP_TX_INVALID_METADATA;
    if (action->source_address > 127u ||
        (action->destination_address > 127u &&
         action->destination_address != 255u))
        return AVIC_MSTP_TX_INVALID_METADATA;
    if (action->destination_address == 255u &&
        (frame.type != AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY ||
         action->action != AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME))
        return AVIC_MSTP_TX_INVALID_METADATA;

    frame.source = action->source_address;
    frame.destination = action->destination_address;
    frame.data = payload;
    frame.data_length = (uint16_t)payload_length;
    status = avic_mstp_frame_encode(&frame, wire, wire_capacity, wire_length);
    return status == AVIC_MSTP_FRAME_OK
        ? AVIC_MSTP_TX_OK : AVIC_MSTP_TX_ENCODE_FAILED;
}

const char *avic_mstp_tx_status_string(avic_mstp_tx_status status)
{
    switch (status) {
    case AVIC_MSTP_TX_OK: return "ok";
    case AVIC_MSTP_TX_NO_FRAME: return "no-frame";
    case AVIC_MSTP_TX_NULL_ARGUMENT: return "null-argument";
    case AVIC_MSTP_TX_UNSUPPORTED_ACTION: return "unsupported-action";
    case AVIC_MSTP_TX_PAYLOAD_REQUIRED: return "payload-required";
    case AVIC_MSTP_TX_INVALID_METADATA: return "invalid-metadata";
    case AVIC_MSTP_TX_ENCODE_FAILED: return "encode-failed";
    default: return "unknown";
    }
}
