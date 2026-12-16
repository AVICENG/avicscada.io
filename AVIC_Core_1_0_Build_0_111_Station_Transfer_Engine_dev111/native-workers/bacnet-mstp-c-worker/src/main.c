#include "mstp_serial_hal.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv)
{
    if (argc == 2 && strcmp(argv[1], "--version") == 0) {
        puts("AVIC BACnet MS/TP C Worker 0.1.0-dev");
        return 0;
    }

#ifdef _WIN32
    const char *handle_text = getenv("AVIC_WORKER_SERIAL_HANDLE");
#else
    const char *handle_text = getenv("AVIC_WORKER_SERIAL_FD");
#endif
    intptr_t serial_handle = (intptr_t)-1;
    avic_mstp_serial_status serial_status =
        avic_mstp_serial_parse_inherited_handle(handle_text, &serial_handle);
    if (serial_status != AVIC_MSTP_SERIAL_OK) {
        fprintf(stderr,
                "BACnet MS/TP Worker requires a valid Supervisor-inherited serial handle: %s\n",
                avic_mstp_serial_status_string(serial_status));
        return 78;
    }

    /* Handle ownership is already held by Rust Supervisor. Until the matching
       lifecycle IPC, upstream dlmstp inherited-handle adapter, NPDU queue
       bridge and bounded service loop are connected, do not configure the
       UART or announce RUNNING. Upstream BACnet Stack is the sole MS/TP MAC;
       AVIC must not add a parallel token/FSM/frame parser. */
    (void)serial_handle;
    fputs("BACnet MS/TP Worker has validated the inherited serial handle, but is not operational: Supervisor lifecycle IPC, upstream dlmstp inherited-handle adapter, NPDU queue bridge, and bounded runtime loop are still pending.\n",
          stderr);
    return 78;
}
