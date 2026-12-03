#define _GNU_SOURCE
#define _DEFAULT_SOURCE
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_event_mux.h"

#include <assert.h>
#include <stdio.h>
#include <unistd.h>
#include <fcntl.h>
#include <stdlib.h>
#include <termios.h>
#include <pty.h>
#include <string.h>

#ifndef _WIN32
int main(void)
{
    int ipc[2];
    int master, slave;
    struct avic_mstp_event_mux mux;
    uint32_t flags = 0u;
    char byte = 'x';
    assert(pipe(ipc) == 0);
    master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC);
    assert(master >= 0);
    assert(grantpt(master) == 0);
    assert(unlockpt(master) == 0);
    /* Open only the PTY slave endpoint in this test; no filesystem WAL/spool. */
    slave = openat(AT_FDCWD, ptsname(master), O_RDWR | O_NOCTTY | O_CLOEXEC);
    assert(slave >= 0);
    { struct termios raw; assert(tcgetattr(slave, &raw) == 0); cfmakeraw(&raw); assert(tcsetattr(slave, TCSANOW, &raw) == 0); }
    mux.ipc_in_fd = ipc[0];
    mux.serial_fd = slave;

    assert(write(ipc[1], &byte, 1u) == 1);
    assert(write(master, &byte, 1u) == 1);
    assert(avic_mstp_event_mux_wait(&mux, 100u, 0u, 0u, &flags) ==
           AVIC_MSTP_MUX_OK);
    assert((flags & AVIC_MSTP_MUX_IPC_READABLE) != 0u);
    assert((flags & AVIC_MSTP_MUX_SERIAL_READABLE) != 0u);
    assert(read(ipc[0], &byte, 1u) == 1);
    assert(read(slave, &byte, 1u) == 1);

    /* After STOP the serial endpoint is removed; IPC remains waitable. */
    mux.serial_fd = -1;
    assert(write(ipc[1], &byte, 1u) == 1);
    flags = 0u;
    assert(avic_mstp_event_mux_wait(&mux, 100u, 0u, 0u, &flags) ==
           AVIC_MSTP_MUX_OK);
    assert((flags & AVIC_MSTP_MUX_IPC_READABLE) != 0u);
    assert((flags & AVIC_MSTP_MUX_SERIAL_READABLE) == 0u);
    assert(read(ipc[0], &byte, 1u) == 1);

    flags = 0u;
    assert(avic_mstp_event_mux_wait(&mux, 100u, 100u, 0u, &flags) ==
           AVIC_MSTP_MUX_TIMEOUT);

    close(slave);
    close(master);
    close(ipc[0]);
    close(ipc[1]);
    puts("BACnet MS/TP event mux readiness tests passed");
    return 0;
}
#else
int main(void)
{
    /* Windows event-handle integration is exercised by the UCRT64 build. */
    puts("BACnet MS/TP event mux Windows compile test passed");
    return 0;
}
#endif
