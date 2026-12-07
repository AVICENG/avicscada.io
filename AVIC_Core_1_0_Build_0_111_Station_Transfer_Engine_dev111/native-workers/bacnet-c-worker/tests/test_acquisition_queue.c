#include "bacnet_acquisition_queue_v1.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static avic_bacnet_avaq_read_request make_request(unsigned n) {
    avic_bacnet_avaq_read_request r;
    memset(&r, 0, sizeof(r));
    strcpy(r.station_id, "station-1");
    strcpy(r.artifact_id, "artifact-1");
    strcpy(r.worker_id, "worker-0001");
    strcpy(r.driver_instance_id, "bacnet-driver-1");
    strcpy(r.worker_session_id, "session-abc");
    strcpy(r.task_id, n == 1u ? "task-1" : "task-2");
    strcpy(r.point_id, "point-1");
    strcpy(r.value_encoding, "real32");
    r.generation = 7;
    r.worker_epoch = 3;
    r.dispatch_sequence = n;
    r.correlation_id = 1000u + n;
    return r;
}

static void test_single_flight_and_phase_order(void) {
    avic_bacnet_acquisition_queue q;
    avic_bacnet_avaq_read_request a = make_request(1u), out;
    avic_bacnet_acquisition_queue_init(&q);
    assert(avic_bacnet_acquisition_queue_push(&q, &a) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(avic_bacnet_acquisition_queue_begin(&q, &out) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(strcmp(out.task_id, a.task_id) == 0);
    assert(avic_bacnet_acquisition_queue_begin(&q, &out) == AVIC_BACNET_ACQ_QUEUE_BUSY);
    assert(avic_bacnet_acquisition_queue_mark_protocol_response(&q, &a) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(q.phase == AVIC_BACNET_ACQ_PROTOCOL_RESPONSE);
    assert(avic_bacnet_acquisition_queue_finish(&q, &a) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(!q.has_active && q.phase == AVIC_BACNET_ACQ_IDLE);
}

static void test_identity_fence_and_wrong_phase(void) {
    avic_bacnet_acquisition_queue q;
    avic_bacnet_avaq_read_request a = make_request(1u), wrong = make_request(2u), out;
    avic_bacnet_acquisition_queue_init(&q);
    assert(avic_bacnet_acquisition_queue_mark_protocol_response(&q, &a) ==
        AVIC_BACNET_ACQ_QUEUE_NO_ACTIVE);
    assert(avic_bacnet_acquisition_queue_push(&q, &a) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(avic_bacnet_acquisition_queue_begin(&q, &out) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(avic_bacnet_acquisition_queue_finish(&q, &wrong) == AVIC_BACNET_ACQ_QUEUE_INVALID);
    assert(avic_bacnet_acquisition_queue_mark_protocol_response(&q, &wrong) ==
        AVIC_BACNET_ACQ_QUEUE_INVALID);
    assert(avic_bacnet_acquisition_queue_mark_protocol_response(&q, &a) ==
        AVIC_BACNET_ACQ_QUEUE_OK);
    assert(avic_bacnet_acquisition_queue_mark_protocol_response(&q, &a) ==
        AVIC_BACNET_ACQ_QUEUE_INVALID);
}

static void test_bounded_backpressure_and_fifo(void) {
    avic_bacnet_acquisition_queue q;
    avic_bacnet_avaq_read_request r, out;
    avic_bacnet_acquisition_queue_init(&q);
    for (unsigned i = 1; i <= AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY; ++i) {
        r = make_request(i);
        assert(avic_bacnet_acquisition_queue_push(&q, &r) == AVIC_BACNET_ACQ_QUEUE_OK);
    }
    assert(avic_bacnet_acquisition_queue_count(&q) == AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY);
    r = make_request(99u);
    assert(avic_bacnet_acquisition_queue_push(&q, &r) == AVIC_BACNET_ACQ_QUEUE_FULL);
    assert(avic_bacnet_acquisition_queue_begin(&q, &out) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(strcmp(out.task_id, "task-1") == 0);
    assert(avic_bacnet_acquisition_queue_count(&q) == AVIC_BACNET_ACQUISITION_QUEUE_CAPACITY - 1u);
}

static void test_duplicate_and_unterminated_identity(void) {
    avic_bacnet_acquisition_queue q;
    avic_bacnet_avaq_read_request a = make_request(1u), out;
    avic_bacnet_acquisition_queue_init(&q);
    assert(avic_bacnet_acquisition_queue_push(&q, &a) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(avic_bacnet_acquisition_queue_push(&q, &a) == AVIC_BACNET_ACQ_QUEUE_DUPLICATE);
    assert(avic_bacnet_acquisition_queue_begin(&q, &out) == AVIC_BACNET_ACQ_QUEUE_OK);
    assert(avic_bacnet_acquisition_queue_push(&q, &a) == AVIC_BACNET_ACQ_QUEUE_DUPLICATE);
    assert(avic_bacnet_acquisition_queue_finish(&q, &a) == AVIC_BACNET_ACQ_QUEUE_OK);
    memset(a.task_id, 'X', sizeof(a.task_id));
    assert(avic_bacnet_acquisition_queue_push(&q, &a) == AVIC_BACNET_ACQ_QUEUE_INVALID);
}

static void test_invalid_request_and_empty_queue(void) {
    avic_bacnet_acquisition_queue q;
    avic_bacnet_avaq_read_request r = make_request(1u), out;
    avic_bacnet_acquisition_queue_init(&q);
    assert(avic_bacnet_acquisition_queue_begin(&q, &out) == AVIC_BACNET_ACQ_QUEUE_EMPTY);
    r.generation = 0;
    assert(avic_bacnet_acquisition_queue_push(&q, &r) == AVIC_BACNET_ACQ_QUEUE_INVALID);
    assert(avic_bacnet_acquisition_queue_count(NULL) == 0u);
}

int main(void) {
    test_single_flight_and_phase_order();
    test_identity_fence_and_wrong_phase();
    test_bounded_backpressure_and_fifo();
    test_invalid_request_and_empty_queue();
    test_duplicate_and_unterminated_identity();
    puts("BACnet AVAQ owner queue tests passed");
    return 0;
}
