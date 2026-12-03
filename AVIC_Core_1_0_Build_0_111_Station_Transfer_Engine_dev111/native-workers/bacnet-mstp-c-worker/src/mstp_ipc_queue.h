#ifndef AVIC_MSTP_IPC_QUEUE_H
#define AVIC_MSTP_IPC_QUEUE_H

#include <stddef.h>
#include <stdint.h>

#define AVIC_MSTP_IPC_QUEUE_MAX_FRAMES 8u
#define AVIC_MSTP_IPC_QUEUE_MAX_BYTES (1024u * 1024u)

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
typedef struct avic_mstp_ipc_queue_sync {
    CRITICAL_SECTION lock;
    CONDITION_VARIABLE not_full;
    HANDLE wakeup_event;
} avic_mstp_ipc_queue_sync;
#else
#include <pthread.h>
typedef struct avic_mstp_ipc_queue_sync {
    pthread_mutex_t lock;
    pthread_cond_t not_full;
} avic_mstp_ipc_queue_sync;
#endif

typedef struct avic_mstp_ipc_queue_item {
    uint8_t *body;
    size_t length;
} avic_mstp_ipc_queue_item;

typedef struct avic_mstp_ipc_queue {
    avic_mstp_ipc_queue_sync sync;
    avic_mstp_ipc_queue_item items[AVIC_MSTP_IPC_QUEUE_MAX_FRAMES];
    size_t head;
    size_t count;
    size_t queued_bytes;
    int closed;
    int close_status;
} avic_mstp_ipc_queue;

int avic_mstp_ipc_queue_init(avic_mstp_ipc_queue *queue);
void avic_mstp_ipc_queue_destroy(avic_mstp_ipc_queue *queue);

/* Blocks the producer while frame-count or byte capacity is exhausted. */
int avic_mstp_ipc_queue_push(avic_mstp_ipc_queue *queue,
                             const uint8_t *body, size_t length);

/* 1=item, 0=empty/open, -1=closed and drained. Caller owns returned body. */
int avic_mstp_ipc_queue_try_pop(avic_mstp_ipc_queue *queue,
                                uint8_t **body, size_t *length);

/* close_status is zero for clean EOF and nonzero for transport/framing error. */
void avic_mstp_ipc_queue_close(avic_mstp_ipc_queue *queue, int close_status);
/* Returns -1 while open, 0 for clean EOF, or the stored nonzero error. */
int avic_mstp_ipc_queue_get_close_status(avic_mstp_ipc_queue *queue);

#ifdef _WIN32
HANDLE avic_mstp_ipc_queue_wakeup_event(avic_mstp_ipc_queue *queue);
#endif

#endif
