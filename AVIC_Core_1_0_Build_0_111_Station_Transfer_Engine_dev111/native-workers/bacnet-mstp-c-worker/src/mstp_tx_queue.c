#include "mstp_tx_queue.h"
#include <string.h>

static bool valid_item(uint8_t destination, avic_mstp_fsm_frame_type type,
                       const uint8_t *payload, size_t length)
{
    if (destination > 127u && destination != 255u) return false;
    if ((unsigned)type > (unsigned)AVIC_MSTP_FSM_REPLY_POSTPONED) return false;
    if (type == AVIC_MSTP_FSM_TOKEN || type == AVIC_MSTP_FSM_POLL_FOR_MASTER ||
        type == AVIC_MSTP_FSM_REPLY_TO_POLL || type == AVIC_MSTP_FSM_REPLY_POSTPONED ||
        type == AVIC_MSTP_FSM_TEST_RESPONSE) return false;
    if (length > AVIC_MSTP_MAX_DATA_LENGTH || (length > 0u && payload == NULL))
        return false;
    if (type == AVIC_MSTP_FSM_TEST_REQUEST ||
        type == AVIC_MSTP_FSM_DATA_EXPECTING_REPLY) {
        if (destination == 255u) return false;
    }
    if (destination == 255u && type != AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY)
        return false;
    return true;
}

void avic_mstp_tx_queue_init(avic_mstp_tx_queue *q)
{
    if (q != NULL) memset(q, 0, sizeof(*q));
}

avic_mstp_tx_queue_status avic_mstp_tx_queue_push(
    avic_mstp_tx_queue *q, uint8_t destination,
    avic_mstp_fsm_frame_type type, const uint8_t *payload, size_t length)
{
    size_t tail;
    avic_mstp_tx_item *item;
    if (q == NULL) return AVIC_MSTP_TX_QUEUE_INVALID_ARGUMENT;
    if (!valid_item(destination, type, payload, length)) {
        ++q->enqueue_rejected_invalid;
        return AVIC_MSTP_TX_QUEUE_INVALID_ITEM;
    }
    if (q->count == AVIC_MSTP_TX_QUEUE_CAPACITY) {
        ++q->enqueue_rejected_full;
        return AVIC_MSTP_TX_QUEUE_FULL;
    }
    tail = (q->head + q->count) % AVIC_MSTP_TX_QUEUE_CAPACITY;
    item = &q->items[tail];
    memset(item, 0, sizeof(*item));
    item->destination = destination;
    item->frame_type = type;
    item->expects_reply = type == AVIC_MSTP_FSM_TEST_REQUEST ||
                          type == AVIC_MSTP_FSM_DATA_EXPECTING_REPLY;
    item->broadcast = destination == 255u;
    item->payload_length = (uint16_t)length;
    if (length != 0u) memcpy(item->payload, payload, length);
    ++q->count;
    return AVIC_MSTP_TX_QUEUE_OK;
}

avic_mstp_tx_queue_status avic_mstp_tx_queue_peek(
    const avic_mstp_tx_queue *q, avic_mstp_tx_item *item)
{
    if (q == NULL || item == NULL) return AVIC_MSTP_TX_QUEUE_INVALID_ARGUMENT;
    if (q->count == 0u) return AVIC_MSTP_TX_QUEUE_EMPTY;
    *item = q->items[q->head];
    return AVIC_MSTP_TX_QUEUE_OK;
}

avic_mstp_tx_queue_status avic_mstp_tx_queue_pop(
    avic_mstp_tx_queue *q, avic_mstp_tx_item *item)
{
    if (q == NULL || item == NULL) return AVIC_MSTP_TX_QUEUE_INVALID_ARGUMENT;
    if (q->count == 0u) return AVIC_MSTP_TX_QUEUE_EMPTY;
    *item = q->items[q->head];
    memset(&q->items[q->head], 0, sizeof(q->items[q->head]));
    q->head = (q->head + 1u) % AVIC_MSTP_TX_QUEUE_CAPACITY;
    --q->count;
    return AVIC_MSTP_TX_QUEUE_OK;
}

size_t avic_mstp_tx_queue_count(const avic_mstp_tx_queue *q)
{
    return q == NULL ? 0u : q->count;
}
