#ifndef AVIC_MSTP_TX_DISPATCH_H
#define AVIC_MSTP_TX_DISPATCH_H
#include "mstp_tx_queue.h"
/*
 * Serialized MAC-loop transaction boundary. prepare() may advance the FSM,
 * but the queue head remains until complete_sent() follows a full HAL send.
 * rollback_not_sent() is valid only when HAL confirms zero bytes were sent.
 * For partial/uncertain transmission, keep pending and fail closed for bus
 * recovery; do not blindly retry. All access must be serialized.
 */
typedef struct avic_mstp_tx_dispatch {
    bool pending;
    avic_mstp_fsm fsm_before;
    avic_mstp_tx_item pending_item;
} avic_mstp_tx_dispatch;
typedef enum avic_mstp_tx_dispatch_status {
    AVIC_MSTP_TX_DISPATCH_OK = 0,
    AVIC_MSTP_TX_DISPATCH_INVALID_ARGUMENT,
    AVIC_MSTP_TX_DISPATCH_ALREADY_PENDING,
    AVIC_MSTP_TX_DISPATCH_FSM_REJECTED,
    AVIC_MSTP_TX_DISPATCH_ITEM_MISMATCH,
    AVIC_MSTP_TX_DISPATCH_NOT_PENDING,
    AVIC_MSTP_TX_DISPATCH_QUEUE_CHANGED
} avic_mstp_tx_dispatch_status;
void avic_mstp_tx_dispatch_init(avic_mstp_tx_dispatch *dispatch);
avic_mstp_tx_dispatch_status avic_mstp_tx_dispatch_prepare(
    avic_mstp_tx_dispatch *dispatch, avic_mstp_tx_queue *queue,
    avic_mstp_fsm *fsm, const avic_mstp_fsm_input *base_input,
    avic_mstp_fsm_output *output);
avic_mstp_tx_dispatch_status avic_mstp_tx_dispatch_complete_sent(
    avic_mstp_tx_dispatch *dispatch, avic_mstp_tx_queue *queue);
avic_mstp_tx_dispatch_status avic_mstp_tx_dispatch_rollback_not_sent(
    avic_mstp_tx_dispatch *dispatch, avic_mstp_fsm *fsm);
#endif
