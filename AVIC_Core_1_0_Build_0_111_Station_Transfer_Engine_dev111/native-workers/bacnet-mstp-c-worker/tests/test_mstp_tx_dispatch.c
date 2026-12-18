#include "mstp_tx_action.h"
#include "mstp_tx_dispatch.h"
#include <stdio.h>
#include <string.h>
static int check(const char *name, int ok)
{
    if (!ok) fprintf(stderr, "%s: failed\n", name);
    return ok;
}
static int acquire_token(avic_mstp_fsm *fsm)
{
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!avic_mstp_fsm_step(fsm, &input, &output) ||
        output.next_state != AVIC_MSTP_MAC_IDLE) return 0;
    memset(&input, 0, sizeof(input));
    input.received_valid_frame = true;
    input.source_address = 9u;
    input.destination_address = 5u;
    input.frame_type = AVIC_MSTP_FSM_TOKEN;
    return avic_mstp_fsm_step(fsm, &input, &output) &&
           output.next_state == AVIC_MSTP_MAC_USE_TOKEN;
}
int main(void)
{
    avic_mstp_fsm fsm;
    avic_mstp_fsm_input input;
    avic_mstp_fsm_output output;
    avic_mstp_tx_queue queue;
    avic_mstp_tx_dispatch dispatch;
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    const uint8_t payload[] = {0x11u, 0x22u, 0x33u};
    size_t wire_length = 0u;
    avic_mstp_tx_queue_init(&queue);
    avic_mstp_tx_dispatch_init(&dispatch);
    if (!check("fsm_init", avic_mstp_fsm_init(&fsm, 5u, 127u, 4u, 35u) == AVIC_MSTP_MAC_OK) ||
        !check("acquire_token", acquire_token(&fsm)) ||
        !check("enqueue", avic_mstp_tx_queue_push(&queue, 9u,
            AVIC_MSTP_FSM_DATA_EXPECTING_REPLY, payload, sizeof(payload)) == AVIC_MSTP_TX_QUEUE_OK))
        return 1;
    memset(&input, 0, sizeof(input));
    input.frame_type = AVIC_MSTP_FSM_UNKNOWN;
    if (!check("prepare_queued_frame",
        avic_mstp_tx_dispatch_prepare(&dispatch, &queue, &fsm, &input, &output) == AVIC_MSTP_TX_DISPATCH_OK &&
        dispatch.pending && output.action == AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME &&
        output.next_state == AVIC_MSTP_MAC_WAIT_FOR_REPLY && avic_mstp_tx_queue_count(&queue) == 1u))
        return 1;
    if (!check("pending_blocks_second_prepare",
        avic_mstp_tx_dispatch_prepare(&dispatch, &queue, &fsm, &input, &output) == AVIC_MSTP_TX_DISPATCH_ALREADY_PENDING))
        return 1;
    if (!check("encode_prepared_item",
        avic_mstp_tx_encode_action(&output, payload, sizeof(payload), wire, sizeof(wire), &wire_length) == AVIC_MSTP_TX_OK &&
        wire_length > 0u))
        return 1;
    if (!check("rollback_when_nothing_was_sent",
        avic_mstp_tx_dispatch_rollback_not_sent(&dispatch, &fsm) == AVIC_MSTP_TX_DISPATCH_OK &&
        !dispatch.pending && fsm.state == AVIC_MSTP_MAC_USE_TOKEN && avic_mstp_tx_queue_count(&queue) == 1u))
        return 1;
    if (!check("prepare_retry",
        avic_mstp_tx_dispatch_prepare(&dispatch, &queue, &fsm, &input, &output) == AVIC_MSTP_TX_DISPATCH_OK &&
        dispatch.pending && output.action == AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME))
        return 1;
    if (!check("commit_only_after_complete_send",
        avic_mstp_tx_dispatch_complete_sent(&dispatch, &queue) == AVIC_MSTP_TX_DISPATCH_OK &&
        !dispatch.pending && fsm.state == AVIC_MSTP_MAC_WAIT_FOR_REPLY && avic_mstp_tx_queue_count(&queue) == 0u))
        return 1;
    if (!check("no_duplicate_commit",
        avic_mstp_tx_dispatch_complete_sent(&dispatch, &queue) == AVIC_MSTP_TX_DISPATCH_NOT_PENDING))
        return 1;
    puts("bacnet_mstp_tx_dispatch_tests=passed");
    return 0;
}
