#include "mstp_event_mux.h"

#include <limits.h>
#include <stddef.h>

#ifndef _WIN32
#include <errno.h>
#include <poll.h>
#endif

#ifdef _WIN32
static DWORD bounded_timeout(uint64_t now_ms, uint64_t fsm_deadline_ms,
                             uint64_t eof_deadline_ms)
{
    uint64_t deadline = 0u;
    if (fsm_deadline_ms != 0u) deadline = fsm_deadline_ms;
    if (eof_deadline_ms != 0u &&
        (deadline == 0u || eof_deadline_ms < deadline))
        deadline = eof_deadline_ms;
    if (deadline == 0u) return INFINITE;
    if (deadline <= now_ms) return 0u;
    {
        uint64_t delta = deadline - now_ms;
        return delta > (uint64_t)MAXDWORD - 1u
            ? MAXDWORD - 1u : (DWORD)delta;
    }
}
#endif

avic_mstp_event_mux_status avic_mstp_event_mux_wait(
    const avic_mstp_event_mux *mux, uint64_t now_ms,
    uint64_t fsm_deadline_ms, uint64_t eof_deadline_ms,
    uint32_t *ready_flags)
{
    if (mux == NULL || ready_flags == NULL) return AVIC_MSTP_MUX_INVALID_ARGUMENT;
    *ready_flags = 0u;
#ifdef _WIN32
    HANDLE handles[2];
    DWORD count = 0u;
    DWORD result;
    if (mux->ipc_wakeup_event == NULL)
        return AVIC_MSTP_MUX_INVALID_ARGUMENT;
    handles[count++] = mux->ipc_wakeup_event;
    if (mux->serial_overlapped_event != NULL)
        handles[count++] = mux->serial_overlapped_event;
    result = WaitForMultipleObjects(count, handles, FALSE,
        bounded_timeout(now_ms, fsm_deadline_ms, eof_deadline_ms));
    if (result == WAIT_TIMEOUT) return AVIC_MSTP_MUX_TIMEOUT;
    if (result == WAIT_FAILED) return AVIC_MSTP_MUX_WAIT_FAILED;
    if (result == WAIT_OBJECT_0) {
        *ready_flags = AVIC_MSTP_MUX_IPC_READABLE;
        return AVIC_MSTP_MUX_OK;
    }
    if (count == 2u && result == WAIT_OBJECT_0 + 1u) {
        *ready_flags = AVIC_MSTP_MUX_SERIAL_READABLE;
        return AVIC_MSTP_MUX_OK;
    }
    return AVIC_MSTP_MUX_WAIT_FAILED;
#else
    struct pollfd descriptors[2];
    nfds_t count = 0u;
    int timeout = -1;
    int result;
    uint64_t deadline = 0u;
    if (mux->ipc_in_fd < 0)
        return AVIC_MSTP_MUX_INVALID_ARGUMENT;
    if (fsm_deadline_ms != 0u) deadline = fsm_deadline_ms;
    if (eof_deadline_ms != 0u &&
        (deadline == 0u || eof_deadline_ms < deadline))
        deadline = eof_deadline_ms;
    if (deadline != 0u) {
        uint64_t delta = deadline > now_ms ? deadline - now_ms : 0u;
        timeout = delta > (uint64_t)INT_MAX ? INT_MAX : (int)delta;
    }
    descriptors[count].fd = mux->ipc_in_fd;
    descriptors[count].events = POLLIN;
    descriptors[count].revents = 0;
    ++count;
    if (mux->serial_fd >= 0) {
        descriptors[count].fd = mux->serial_fd;
        descriptors[count].events = POLLIN;
        descriptors[count].revents = 0;
        ++count;
    }
    do { result = poll(descriptors, count, timeout); }
    while (result < 0 && errno == EINTR);
    if (result < 0) return AVIC_MSTP_MUX_WAIT_FAILED;
    if (result == 0) return AVIC_MSTP_MUX_TIMEOUT;
    if ((descriptors[0].revents & (POLLERR | POLLNVAL)) != 0)
        return AVIC_MSTP_MUX_WAIT_FAILED;
    if ((descriptors[0].revents & POLLHUP) != 0)
        *ready_flags |= AVIC_MSTP_MUX_IPC_EOF;
    if ((descriptors[0].revents & POLLIN) != 0)
        *ready_flags |= AVIC_MSTP_MUX_IPC_READABLE;
    if (count > 1u) {
        if ((descriptors[1].revents & (POLLERR | POLLHUP | POLLNVAL)) != 0)
            *ready_flags |= AVIC_MSTP_MUX_SERIAL_ERROR;
        if ((descriptors[1].revents & POLLIN) != 0)
            *ready_flags |= AVIC_MSTP_MUX_SERIAL_READABLE;
    }
    return *ready_flags != 0u ? AVIC_MSTP_MUX_OK : AVIC_MSTP_MUX_WAIT_FAILED;
#endif
}
