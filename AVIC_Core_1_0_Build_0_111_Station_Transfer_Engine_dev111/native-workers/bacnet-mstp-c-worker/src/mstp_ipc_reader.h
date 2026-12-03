#ifndef AVIC_MSTP_IPC_READER_H
#define AVIC_MSTP_IPC_READER_H

#include "mstp_ipc_framing.h"
#include "mstp_ipc_queue.h"

#ifdef _WIN32
#include <windows.h>
typedef struct avic_mstp_ipc_reader {
    HANDLE thread;
    HANDLE input_handle;
    avic_mstp_ipc_queue *queue;
    avic_mstp_ipc_framer framer;
    int started;
} avic_mstp_ipc_reader;
#else
typedef struct avic_mstp_ipc_reader {
    int unavailable;
} avic_mstp_ipc_reader;
#endif

/* Windows: starts one blocking stdin reader; queue backpressure stops ReadFile. */
int avic_mstp_ipc_reader_start(avic_mstp_ipc_reader *reader,
                               avic_mstp_ipc_queue *queue,
#ifdef _WIN32
                               HANDLE input_handle
#else
                               int input_handle
#endif
                               );
/* Waits for the reader to observe EOF/error and release its thread resources. */
int avic_mstp_ipc_reader_join(avic_mstp_ipc_reader *reader);
void avic_mstp_ipc_reader_destroy(avic_mstp_ipc_reader *reader);

#endif
