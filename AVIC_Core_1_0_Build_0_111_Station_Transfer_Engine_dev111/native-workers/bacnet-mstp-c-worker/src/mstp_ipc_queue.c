#include "mstp_ipc_queue.h"

#include <stdlib.h>
#include <string.h>

static void lock_queue(avic_mstp_ipc_queue *queue)
{
#ifdef _WIN32
    EnterCriticalSection(&queue->sync.lock);
#else
    (void)pthread_mutex_lock(&queue->sync.lock);
#endif
}
static void unlock_queue(avic_mstp_ipc_queue *queue)
{
#ifdef _WIN32
    LeaveCriticalSection(&queue->sync.lock);
#else
    (void)pthread_mutex_unlock(&queue->sync.lock);
#endif
}
static void wait_not_full(avic_mstp_ipc_queue *queue)
{
#ifdef _WIN32
    (void)SleepConditionVariableCS(&queue->sync.not_full,
                                   &queue->sync.lock, INFINITE);
#else
    (void)pthread_cond_wait(&queue->sync.not_full, &queue->sync.lock);
#endif
}
static void signal_not_full(avic_mstp_ipc_queue *queue)
{
#ifdef _WIN32
    WakeConditionVariable(&queue->sync.not_full);
#else
    (void)pthread_cond_signal(&queue->sync.not_full);
#endif
}
static void broadcast_not_full(avic_mstp_ipc_queue *queue)
{
#ifdef _WIN32
    WakeAllConditionVariable(&queue->sync.not_full);
#else
    (void)pthread_cond_broadcast(&queue->sync.not_full);
#endif
}
static void signal_wakeup(avic_mstp_ipc_queue *queue)
{
#ifdef _WIN32
    (void)SetEvent(queue->sync.wakeup_event);
#else
    (void)queue;
#endif
}

int avic_mstp_ipc_queue_init(avic_mstp_ipc_queue *queue)
{
    if (queue == NULL) return 0;
    memset(queue, 0, sizeof(*queue));
#ifdef _WIN32
    InitializeCriticalSection(&queue->sync.lock);
    InitializeConditionVariable(&queue->sync.not_full);
    queue->sync.wakeup_event = CreateEventA(NULL, TRUE, FALSE, NULL);
    if (queue->sync.wakeup_event == NULL) {
        DeleteCriticalSection(&queue->sync.lock);
        return 0;
    }
#else
    if (pthread_mutex_init(&queue->sync.lock, NULL) != 0) return 0;
    if (pthread_cond_init(&queue->sync.not_full, NULL) != 0) {
        (void)pthread_mutex_destroy(&queue->sync.lock);
        return 0;
    }
#endif
    return 1;
}

void avic_mstp_ipc_queue_destroy(avic_mstp_ipc_queue *queue)
{
    if (queue == NULL) return;
    lock_queue(queue);
    for (size_t i = 0u; i < AVIC_MSTP_IPC_QUEUE_MAX_FRAMES; ++i) {
        free(queue->items[i].body);
        queue->items[i].body = NULL;
        queue->items[i].length = 0u;
    }
    queue->count = 0u;
    queue->queued_bytes = 0u;
    queue->closed = 1;
    broadcast_not_full(queue);
    unlock_queue(queue);
#ifdef _WIN32
    if (queue->sync.wakeup_event != NULL) CloseHandle(queue->sync.wakeup_event);
    DeleteCriticalSection(&queue->sync.lock);
#else
    (void)pthread_cond_destroy(&queue->sync.not_full);
    (void)pthread_mutex_destroy(&queue->sync.lock);
#endif
}

int avic_mstp_ipc_queue_push(avic_mstp_ipc_queue *queue,
                             const uint8_t *body, size_t length)
{
    uint8_t *copy;
    size_t tail;
    if (queue == NULL || body == NULL || length == 0u ||
        length > AVIC_MSTP_IPC_QUEUE_MAX_BYTES) return 0;
    copy = (uint8_t *)malloc(length);
    if (copy == NULL) return 0;
    memcpy(copy, body, length);

    lock_queue(queue);
    while (!queue->closed &&
           (queue->count >= AVIC_MSTP_IPC_QUEUE_MAX_FRAMES ||
            queue->queued_bytes > AVIC_MSTP_IPC_QUEUE_MAX_BYTES - length))
        wait_not_full(queue);
    if (queue->closed) {
        unlock_queue(queue);
        free(copy);
        return 0;
    }
    tail = (queue->head + queue->count) % AVIC_MSTP_IPC_QUEUE_MAX_FRAMES;
    queue->items[tail].body = copy;
    queue->items[tail].length = length;
    ++queue->count;
    queue->queued_bytes += length;
    signal_wakeup(queue);
    unlock_queue(queue);
    return 1;
}

int avic_mstp_ipc_queue_try_pop(avic_mstp_ipc_queue *queue,
                                uint8_t **body, size_t *length)
{
    avic_mstp_ipc_queue_item item;
    if (queue == NULL || body == NULL || length == NULL) return -1;
    *body = NULL;
    *length = 0u;
    lock_queue(queue);
    if (queue->count == 0u) {
        const int closed = queue->closed;
        unlock_queue(queue);
        return closed ? -1 : 0;
    }
    item = queue->items[queue->head];
    queue->items[queue->head].body = NULL;
    queue->items[queue->head].length = 0u;
    queue->head = (queue->head + 1u) % AVIC_MSTP_IPC_QUEUE_MAX_FRAMES;
    --queue->count;
    queue->queued_bytes -= item.length;
    signal_not_full(queue);
#ifdef _WIN32
    if (queue->count == 0u && !queue->closed)
        (void)ResetEvent(queue->sync.wakeup_event);
#endif
    unlock_queue(queue);
    *body = item.body;
    *length = item.length;
    return 1;
}

void avic_mstp_ipc_queue_close(avic_mstp_ipc_queue *queue, int close_status)
{
    if (queue == NULL) return;
    lock_queue(queue);
    queue->closed = 1;
    queue->close_status = close_status;
    broadcast_not_full(queue);
    signal_wakeup(queue);
    unlock_queue(queue);
}

#ifdef _WIN32
HANDLE avic_mstp_ipc_queue_wakeup_event(avic_mstp_ipc_queue *queue)
{
    return queue == NULL ? NULL : queue->sync.wakeup_event;
}
#endif

int avic_mstp_ipc_queue_get_close_status(avic_mstp_ipc_queue *queue)
{
    int status;
    if (queue == NULL) return -2;
    lock_queue(queue);
    status = queue->closed ? queue->close_status : -1;
    unlock_queue(queue);
    return status;
}
