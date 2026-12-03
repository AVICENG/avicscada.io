#ifndef AVIC_MSTP_EVENT_MUX_H
#define AVIC_MSTP_EVENT_MUX_H

#include <stdint.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
typedef struct avic_mstp_event_mux {
    HANDLE ipc_wakeup_event;
    HANDLE serial_overlapped_event;
} avic_mstp_event_mux;
#else
typedef struct avic_mstp_event_mux {
    int ipc_in_fd;
    int serial_fd;
} avic_mstp_event_mux;
#endif

typedef enum avic_mstp_event_mux_status {
    AVIC_MSTP_MUX_OK = 0,
    AVIC_MSTP_MUX_TIMEOUT,
    AVIC_MSTP_MUX_INVALID_ARGUMENT,
    AVIC_MSTP_MUX_WAIT_FAILED
} avic_mstp_event_mux_status;

enum {
    AVIC_MSTP_MUX_IPC_READABLE = 1u,
    AVIC_MSTP_MUX_IPC_EOF = 2u,
    AVIC_MSTP_MUX_SERIAL_READABLE = 4u,
    AVIC_MSTP_MUX_SERIAL_ERROR = 8u
};

/*
 * Wait on IPC and serial readiness. now_ms and absolute deadlines must use
 * the same monotonic clock. A zero deadline means "not armed".
 *
 * Linux consumes ipc_in_fd + serial_fd with poll(). Windows consumes events
 * signalled by the IPC reader thread and an OVERLAPPED serial read operation.
 * The caller owns all descriptors, handles, threads and event reset policy.
 */
avic_mstp_event_mux_status avic_mstp_event_mux_wait(
    const avic_mstp_event_mux *mux, uint64_t now_ms,
    uint64_t fsm_deadline_ms, uint64_t eof_deadline_ms,
    uint32_t *ready_flags);

#endif
