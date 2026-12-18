#include "mstp_tx_dispatch.h"
#include <string.h>
static bool same_item(const avic_mstp_tx_item *a, const avic_mstp_tx_item *b)
{
    return a->destination == b->destination &&
           a->frame_type == b->frame_type &&
           a->expects_reply == b->expects_reply &&
           a->broadcast == b->broadcast &&
           a->payload_length == b->payload_length &&
           memcmp(a->payload, b->payload, a->payload_length) == 0;
}
void avic_mstp_tx_dispatch_init(avic_mstp_tx_dispatch *dispatch)
{
    if (dispatch != NULL) memset(dispatch, 0, sizeof(*dispatch));
}
avic_mstp_tx_dispatch_status avic_mstp_tx_dispatch_prepare(
    avic_mstp_tx_dispatch *dispatch, avic_mstp_tx_queue *queue,
    avic_mstp_fsm *fsm, const avic_mstp_fsm_input *base_input,
    avic_mstp_fsm_output *output)
{
    avic_mstp_fsm_input input;
    avic_mstp_tx_item item;
    avic_mstp_tx_queue_status queue_status;
    avic_mstp_fsm snapshot;
    bool item_available = false;
    if (dispatch == NULL || queue == NULL || fsm == NULL ||
        base_input == NULL || output == NULL)
        return AVIC_MSTP_TX_DISPATCH_INVALID_ARGUMENT;
    if (dispatch->pending) return AVIC_MSTP_TX_DISPATCH_ALREADY_PENDING;
    input = *base_input;
    memset(&item, 0, sizeof(item));
    queue_status = avic_mstp_tx_queue_peek(queue, &item);
    if (queue_status == AVIC_MSTP_TX_QUEUE_OK) {
        item_available = true;
        input.queued_frame_available = true;
        input.queued_frame_expects_reply = item.expects_reply;
        input.queued_frame_is_broadcast = item.broadcast;
        input.queued_destination_address = item.destination;
        input.queued_frame_type = item.frame_type;
    } else if (queue_status == AVIC_MSTP_TX_QUEUE_EMPTY) {
        input.queued_frame_available = false;
        input.queued_frame_expects_reply = false;
        input.queued_frame_is_broadcast = false;
        input.queued_destination_address = 0u;
        input.queued_frame_type = AVIC_MSTP_FSM_UNKNOWN;
    } else {
        return AVIC_MSTP_TX_DISPATCH_INVALID_ARGUMENT;
    }
    snapshot = *fsm;
    if (!avic_mstp_fsm_step(fsm, &input, output)) {
        *fsm = snapshot;
        return AVIC_MSTP_TX_DISPATCH_FSM_REJECTED;
    }
    if (output->action == AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME) {
        if (!item_available || output->destination_address != item.destination ||
            output->outbound_frame_type != item.frame_type) {
            *fsm = snapshot;
            return AVIC_MSTP_TX_DISPATCH_ITEM_MISMATCH;
        }
        dispatch->fsm_before = snapshot;
        dispatch->pending_item = item;
        dispatch->pending = true;
    }
    return AVIC_MSTP_TX_DISPATCH_OK;
}
avic_mstp_tx_dispatch_status avic_mstp_tx_dispatch_complete_sent(
    avic_mstp_tx_dispatch *dispatch, avic_mstp_tx_queue *queue)
{
    avic_mstp_tx_item current, removed;
    if (dispatch == NULL || queue == NULL)
        return AVIC_MSTP_TX_DISPATCH_INVALID_ARGUMENT;
    if (!dispatch->pending) return AVIC_MSTP_TX_DISPATCH_NOT_PENDING;
    if (avic_mstp_tx_queue_peek(queue, &current) != AVIC_MSTP_TX_QUEUE_OK ||
        !same_item(&current, &dispatch->pending_item))
        return AVIC_MSTP_TX_DISPATCH_QUEUE_CHANGED;
    if (avic_mstp_tx_queue_pop(queue, &removed) != AVIC_MSTP_TX_QUEUE_OK ||
        !same_item(&removed, &dispatch->pending_item))
        return AVIC_MSTP_TX_DISPATCH_QUEUE_CHANGED;
    memset(&dispatch->pending_item, 0, sizeof(dispatch->pending_item));
    dispatch->pending = false;
    return AVIC_MSTP_TX_DISPATCH_OK;
}
avic_mstp_tx_dispatch_status avic_mstp_tx_dispatch_rollback_not_sent(
    avic_mstp_tx_dispatch *dispatch, avic_mstp_fsm *fsm)
{
    if (dispatch == NULL || fsm == NULL)
        return AVIC_MSTP_TX_DISPATCH_INVALID_ARGUMENT;
    if (!dispatch->pending) return AVIC_MSTP_TX_DISPATCH_NOT_PENDING;
    *fsm = dispatch->fsm_before;
    memset(&dispatch->fsm_before, 0, sizeof(dispatch->fsm_before));
    memset(&dispatch->pending_item, 0, sizeof(dispatch->pending_item));
    dispatch->pending = false;
    return AVIC_MSTP_TX_DISPATCH_OK;
}
