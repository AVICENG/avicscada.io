#include "mstp_tx_queue.h"
#include <stdio.h>
#include <string.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "failed: %s\n", #x); return 1; } } while (0)

int main(void)
{
    avic_mstp_tx_queue q;
    avic_mstp_tx_item item;
    uint8_t payload[] = {0x11u, 0x22u, 0x33u};
    size_t n;
    avic_mstp_tx_queue_init(&q);
    CHECK(avic_mstp_tx_queue_pop(&q, &item) == AVIC_MSTP_TX_QUEUE_EMPTY);
    CHECK(avic_mstp_tx_queue_push(&q, 9u, AVIC_MSTP_FSM_DATA_EXPECTING_REPLY,
                                  payload, sizeof(payload)) == AVIC_MSTP_TX_QUEUE_OK);
    memset(payload, 0xEE, sizeof(payload));
    CHECK(avic_mstp_tx_queue_peek(&q, &item) == AVIC_MSTP_TX_QUEUE_OK);
    CHECK(item.expects_reply && !item.broadcast && item.destination == 9u);
    CHECK(item.payload[0] == 0x11u && item.payload[2] == 0x33u);
    CHECK(avic_mstp_tx_queue_pop(&q, &item) == AVIC_MSTP_TX_QUEUE_OK);
    CHECK(avic_mstp_tx_queue_count(&q) == 0u);
    for (n = 0u; n < AVIC_MSTP_TX_QUEUE_CAPACITY; ++n)
        CHECK(avic_mstp_tx_queue_push(&q, 10u, AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY,
                                      NULL, 0u) == AVIC_MSTP_TX_QUEUE_OK);
    CHECK(avic_mstp_tx_queue_push(&q, 10u, AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY,
                                  NULL, 0u) == AVIC_MSTP_TX_QUEUE_FULL);
    CHECK(avic_mstp_tx_queue_count(&q) == AVIC_MSTP_TX_QUEUE_CAPACITY);
    CHECK(q.enqueue_rejected_full == 1u);
    CHECK(avic_mstp_tx_queue_pop(&q, &item) == AVIC_MSTP_TX_QUEUE_OK);
    CHECK(avic_mstp_tx_queue_push(&q, 11u, AVIC_MSTP_FSM_TEST_REQUEST,
                                  NULL, 0u) == AVIC_MSTP_TX_QUEUE_OK);
    CHECK(avic_mstp_tx_queue_count(&q) == AVIC_MSTP_TX_QUEUE_CAPACITY);
    CHECK(avic_mstp_tx_queue_push(&q, 255u, AVIC_MSTP_FSM_DATA_EXPECTING_REPLY,
                                  NULL, 0u) == AVIC_MSTP_TX_QUEUE_INVALID_ITEM);
    CHECK(avic_mstp_tx_queue_push(&q, 255u, AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY,
                                  NULL, 0u) == AVIC_MSTP_TX_QUEUE_FULL);
    CHECK(q.enqueue_rejected_invalid == 1u);
    puts("bacnet_mstp_tx_queue_tests=passed");
    return 0;
}
