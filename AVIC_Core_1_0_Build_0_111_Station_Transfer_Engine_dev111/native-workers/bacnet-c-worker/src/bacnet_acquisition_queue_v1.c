#include "bacnet_acquisition_queue_v1.h"

#include <string.h>

static int valid_text(const char *value, size_t capacity) {
    if (!value || capacity == 0u) return 0;
    const char *terminator = (const char *)memchr(value, '\0', capacity);
    return terminator != NULL && terminator != value;
}

static int valid_request(const avic_bacnet_avaq_read_request *request) {
    return request &&
        valid_text(request->station_id, sizeof(request->station_id)) &&
        valid_text(request->artifact_id, sizeof(request->artifact_id)) &&
        valid_text(request->worker_id, sizeof(request->worker_id)) &&
        valid_text(request->driver_instance_id, sizeof(request->driver_instance_id)) &&
        valid_text(request->worker_session_id, sizeof(request->worker_session_id)) &&
        valid_text(request->task_id, sizeof(request->task_id)) &&
        valid_text(request->point_id, sizeof(request->point_id)) &&
        valid_text(request->value_encoding, sizeof(request->value_encoding)) &&
        request->generation != 0u && request->worker_epoch != 0u &&
        request->dispatch_sequence != 0u && request->correlation_id != 0u;
}

static int same_identity(const avic_bacnet_avaq_read_request *a,
                         const avic_bacnet_avaq_read_request *b) {
    return a && b &&
        strcmp(a->station_id, b->station_id) == 0 &&
        strcmp(a->artifact_id, b->artifact_id) == 0 &&
        a->generation == b->generation &&
        strcmp(a->worker_id, b->worker_id) == 0 &&
        strcmp(a->driver_instance_id, b->driver_instance_id) == 0 &&
        a->worker_epoch == b->worker_epoch &&
        strcmp(a->worker_session_id, b->worker_session_id) == 0 &&
        strcmp(a->task_id, b->task_id) == 0 &&
        a->dispatch_sequence == b->dispatch_sequence &&
        a->correlation_id == b->correlation_id;
}

void avic_bacnet_acquisition_queue_init(avic_bacnet_acquisition_queue *queue) {
    if (queue) memset(queue, 0, sizeof(*queue));
}

avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_push(
    avic_bacnet_acquisition_queue *queue,
    const avic_bacnet_avaq_read_request *request) {
    if (!queue || !valid_request(request) ||
        queue->head >= AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        queue->count > AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        (queue->has_active != 0 && queue->has_active != 1)) {
        return AVIC_BACNET_ACQ_QUEUE_INVALID;
    }
    if (queue->has_active && same_identity(&queue->active, request)) {
        return AVIC_BACNET_ACQ_QUEUE_DUPLICATE;
    }
    for (size_t i = 0; i < queue->count; ++i) {
        size_t index = (queue->head + i) % AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY;
        if (same_identity(&queue->entries[index], request)) {
            return AVIC_BACNET_ACQ_QUEUE_DUPLICATE;
        }
    }
    if (queue->count >= AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY) {
        return AVIC_BACNET_ACQ_QUEUE_FULL;
    }
    size_t tail = (queue->head + queue->count) %
        AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY;
    queue->entries[tail] = *request;
    queue->count++;
    return AVIC_BACNET_ACQ_QUEUE_OK;
}

avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_begin(
    avic_bacnet_acquisition_queue *queue,
    avic_bacnet_avaq_read_request *request_out) {
    if (!queue || !request_out ||
        queue->head >= AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        queue->count > AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        (queue->has_active != 0 && queue->has_active != 1)) return AVIC_BACNET_ACQ_QUEUE_INVALID;
    if (queue->has_active) return AVIC_BACNET_ACQ_QUEUE_BUSY;
    if (!queue->count) return AVIC_BACNET_ACQ_QUEUE_EMPTY;
    queue->active = queue->entries[queue->head];
    memset(&queue->entries[queue->head], 0, sizeof(queue->entries[queue->head]));
    queue->head = (queue->head + 1u) % AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY;
    queue->count--;
    queue->phase = AVIC_BACNET_ACQ_DISPATCHED;
    queue->has_active = 1;
    *request_out = queue->active;
    return AVIC_BACNET_ACQ_QUEUE_OK;
}

avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_mark_protocol_response(
    avic_bacnet_acquisition_queue *queue,
    const avic_bacnet_avaq_read_request *identity) {
    if (!queue || !valid_request(identity) ||
        queue->head >= AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        queue->count > AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        (queue->has_active != 0 && queue->has_active != 1)) return AVIC_BACNET_ACQ_QUEUE_INVALID;
    if (!queue->has_active) return AVIC_BACNET_ACQ_QUEUE_NO_ACTIVE;
    if (!same_identity(&queue->active, identity)) return AVIC_BACNET_ACQ_QUEUE_INVALID;
    if (queue->phase != AVIC_BACNET_ACQ_DISPATCHED) return AVIC_BACNET_ACQ_QUEUE_INVALID;
    queue->phase = AVIC_BACNET_ACQ_PROTOCOL_RESPONSE;
    return AVIC_BACNET_ACQ_QUEUE_OK;
}

avic_bacnet_acquisition_queue_status avic_bacnet_acquisition_queue_finish(
    avic_bacnet_acquisition_queue *queue,
    const avic_bacnet_avaq_read_request *identity) {
    if (!queue || !valid_request(identity) ||
        queue->head >= AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        queue->count > AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY ||
        (queue->has_active != 0 && queue->has_active != 1)) return AVIC_BACNET_ACQ_QUEUE_INVALID;
    if (!queue->has_active) return AVIC_BACNET_ACQ_QUEUE_NO_ACTIVE;
    if (!same_identity(&queue->active, identity)) return AVIC_BACNET_ACQ_QUEUE_INVALID;
    memset(&queue->active, 0, sizeof(queue->active));
    queue->phase = AVIC_BACNET_ACQ_IDLE;
    queue->has_active = 0;
    return AVIC_BACNET_ACQ_QUEUE_OK;
}

size_t avic_bacnet_acquisition_queue_count(
    const avic_bacnet_acquisition_queue *queue) {
    return queue ? queue->count : 0u;
}
