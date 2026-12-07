#ifndef AVIC_BACNET_ACQUISITION_QUEUE_V1_H
#define AVIC_BACNET_ACQUISITION_QUEUE_V1_H

#include "avic_bacnet_avaq_contract_v1.h"

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY 32u

typedef enum avic_bacnet_acquisition_queue_status {
    AVIC_BACNET_ACQ_QUEUE_OK = 0,
    AVIC_BACNET_ACQ_QUEUE_FULL,
    AVIC_BACNET_ACQ_QUEUE_BUSY,
    AVIC_BACNET_ACQ_QUEUE_EMPTY,
    AVIC_BACNET_ACQ_QUEUE_NO_ACTIVE,
    AVIC_BACNET_ACQ_QUEUE_INVALID,
    AVIC_BACNET_ACQ_QUEUE_DUPLICATE
} avic_bacnet_acquisition_queue_status;

typedef enum avic_bacnet_acquisition_phase {
    AVIC_BACNET_ACQ_IDLE = 0,
    AVIC_BACNET_ACQ_DISPATCHED,
    AVIC_BACNET_ACQ_PROTOCOL_RESPONSE
} avic_bacnet_acquisition_phase;

/* Single-owner data structure: only the BACnet owner loop may mutate it.
 * Capacity is 32 pending requests plus one active single-flight request. */
typedef struct avic_bacnet_acquisition_queue {
    avic_bacnet_avaq_read_request entries[AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY];
    size_t head;
    size_t count;
    avic_bacnet_avaq_read_request active;
    avic_bacnet_acquisition_phase phase;
    int has_active;
} avic_bacnet_acquisition_queue;

void avic_bacnet_acquisition_queue_init(avic_bacnet_acquisition_queue *queue);
avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_push(
    avic_bacnet_acquisition_queue *queue,
    const avic_bacnet_avaq_read_request *request);
/* Transfers the next queued request into the single active slot. */
avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_begin(
    avic_bacnet_acquisition_queue *queue,
    avic_bacnet_avaq_read_request *request_out);
/* Marks that the BACnet stack has received the matching protocol response. */
avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_mark_protocol_response(
    avic_bacnet_acquisition_queue *queue,
    const avic_bacnet_avaq_read_request *identity);
/* Completes or rejects the active request and releases the single-flight slot. */
avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_finish(
    avic_bacnet_acquisition_queue *queue,
    const avic_bacnet_avaq_read_request *identity);
size_t avic_bacnet_acquisition_queue_count(
    const avic_bacnet_acquisition_queue *queue);

#ifdef __cplusplus
}
#endif
#endif
