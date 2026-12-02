#ifndef AVIC_MSTP_TX_QUEUE_H
#define AVIC_MSTP_TX_QUEUE_H

#include "mstp_fsm.h"
#include "mstp_frame.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define AVIC_MSTP_TX_QUEUE_CAPACITY 8u

typedef struct avic_mstp_tx_item {
    uint8_t destination;
    avic_mstp_fsm_frame_type frame_type;
    bool expects_reply;
    bool broadcast;
    uint16_t payload_length;
    uint8_t payload[AVIC_MSTP_MAX_DATA_LENGTH];
} avic_mstp_tx_item;

typedef enum avic_mstp_tx_queue_status {
    AVIC_MSTP_TX_QUEUE_OK = 0,
    AVIC_MSTP_TX_QUEUE_INVALID_ARGUMENT,
    AVIC_MSTP_TX_QUEUE_INVALID_ITEM,
    AVIC_MSTP_TX_QUEUE_FULL,
    AVIC_MSTP_TX_QUEUE_EMPTY
} avic_mstp_tx_queue_status;

typedef struct avic_mstp_tx_queue {
    avic_mstp_tx_item items[AVIC_MSTP_TX_QUEUE_CAPACITY];
    size_t head;
    size_t count;
    uint64_t enqueue_rejected_full;
    uint64_t enqueue_rejected_invalid;
} avic_mstp_tx_queue;

void avic_mstp_tx_queue_init(avic_mstp_tx_queue *queue);
avic_mstp_tx_queue_status avic_mstp_tx_queue_push(
    avic_mstp_tx_queue *queue, uint8_t destination,
    avic_mstp_fsm_frame_type frame_type,
    const uint8_t *payload, size_t payload_length);
avic_mstp_tx_queue_status avic_mstp_tx_queue_peek(
    const avic_mstp_tx_queue *queue, avic_mstp_tx_item *item);
avic_mstp_tx_queue_status avic_mstp_tx_queue_pop(
    avic_mstp_tx_queue *queue, avic_mstp_tx_item *item);
size_t avic_mstp_tx_queue_count(const avic_mstp_tx_queue *queue);

#endif
