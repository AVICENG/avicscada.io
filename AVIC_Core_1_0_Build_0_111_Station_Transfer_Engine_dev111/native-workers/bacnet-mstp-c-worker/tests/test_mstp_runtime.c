#define _GNU_SOURCE
#define _DEFAULT_SOURCE
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_runtime.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
int main(void)
{
    avic_mstp_serial serial = {0};
    avic_mstp_fsm_output action = {0};
    action.action = AVIC_MSTP_FSM_ACTION_SEND_TOKEN;
    action.source_address = 1u;
    action.destination_address = 2u;
    action.outbound_frame_type = AVIC_MSTP_FSM_TOKEN;
    assert(avic_mstp_runtime_send_action(&serial, &action, NULL, 0u, 100) ==
           AVIC_MSTP_RUNTIME_INVALID_ARGUMENT);
    puts("BACnet MS/TP runtime transport fail-closed test passed");
    return 0;
}
#else
#include <fcntl.h>
#include <pty.h>
#include <unistd.h>

int main(void)
{
    avic_mstp_serial serial;
    int master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC);
    assert(master >= 0);
    assert(grantpt(master) == 0);
    assert(unlockpt(master) == 0);
    char *slave_name = ptsname(master);
    assert(slave_name != NULL);
    int slave = openat(AT_FDCWD, slave_name, O_RDWR | O_NOCTTY | O_CLOEXEC);
    assert(slave >= 0);
    assert(dup2(slave, 198) == 198);
    assert(setenv("AVIC_WORKER_SERIAL_FD", "198", 1) == 0);
    assert(avic_mstp_serial_open(&serial, 38400, "none"));

    avic_mstp_fsm_output action = {0};
    action.action = AVIC_MSTP_FSM_ACTION_SEND_TOKEN;
    action.source_address = 1u;
    action.destination_address = 2u;
    action.outbound_frame_type = AVIC_MSTP_FSM_TOKEN;
    assert(avic_mstp_runtime_send_action(&serial, &action, NULL, 0u, 100) ==
           AVIC_MSTP_RUNTIME_OK);

    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH] = {0};
    ssize_t count = read(master, wire, sizeof(wire));
    assert(count > 0);
    avic_mstp_frame decoded;
    uint8_t payload[AVIC_MSTP_MAX_DATA_LENGTH];
    assert(avic_mstp_frame_decode(wire, (size_t)count, &decoded,
                                  payload, sizeof(payload)) == AVIC_MSTP_FRAME_OK);
    assert(decoded.type == AVIC_MSTP_FRAME_TOKEN);
    assert(decoded.source == 1u && decoded.destination == 2u);
    assert(decoded.data_length == 0u);

    action.action = AVIC_MSTP_FSM_ACTION_SEND_QUEUED_FRAME;
    action.outbound_frame_type = AVIC_MSTP_FSM_DATA_NOT_EXPECTING_REPLY;
    action.destination_address = 255u;
    assert(avic_mstp_runtime_send_action(&serial, &action, NULL, 0u, 100) ==
           AVIC_MSTP_RUNTIME_ENCODE_FAILED);

    avic_mstp_serial_close(&serial);
    assert(fcntl(198, F_GETFD) >= 0);
    close(198);
    close(slave);
    close(master);
    puts("BACnet MS/TP FSM-to-TX-to-inherited-serial integration test passed");
    return 0;
}
#endif
