#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_ipc_queue.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(void)
{
    avic_mstp_ipc_queue queue;
    const uint8_t first[] = "{\"kind\":\"hello\"}";
    const uint8_t second[] = "{\"kind\":\"status\"}";
    uint8_t *body = NULL;
    size_t length = 0u;
    assert(avic_mstp_ipc_queue_init(&queue));
    assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == 0);
    for (size_t i = 0u; i < AVIC_MSTP_IPC_QUEUE_MAX_FRAMES; ++i)
        assert(avic_mstp_ipc_queue_push(&queue, first, sizeof(first)));
    assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == 1);
    assert(length == sizeof(first) && memcmp(body, first, length) == 0);
    free(body);
    assert(avic_mstp_ipc_queue_push(&queue, second, sizeof(second)));
    for (size_t i = 0u; i < AVIC_MSTP_IPC_QUEUE_MAX_FRAMES; ++i) {
        assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == 1);
        assert(body != NULL && length > 0u);
        free(body);
    }
    assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == 0);
    avic_mstp_ipc_queue_close(&queue, 0);
    assert(avic_mstp_ipc_queue_get_close_status(&queue) == 0);
    assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == -1);
    assert(!avic_mstp_ipc_queue_push(&queue, first, sizeof(first)));
    avic_mstp_ipc_queue_destroy(&queue);

    assert(avic_mstp_ipc_queue_init(&queue));
    avic_mstp_ipc_queue_close(&queue, 17);
    assert(avic_mstp_ipc_queue_get_close_status(&queue) == 17);
    assert(avic_mstp_ipc_queue_try_pop(&queue, &body, &length) == -1);
    avic_mstp_ipc_queue_destroy(&queue);
    puts("BACnet MS/TP bounded IPC queue tests passed");
    return 0;
}
