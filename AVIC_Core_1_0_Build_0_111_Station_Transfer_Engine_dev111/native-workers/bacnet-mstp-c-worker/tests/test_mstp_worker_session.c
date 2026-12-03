#define _GNU_SOURCE
#define _DEFAULT_SOURCE
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_worker_session.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
int main(void)
{
    avic_mstp_worker_session session;
    avic_mstp_config config;
    memset(&session, 0, sizeof(session));
    memset(&config, 0, sizeof(config));
    assert(avic_mstp_worker_initialize(&session, 41u) == AVIC_MSTP_SESSION_OK);
    assert(avic_mstp_worker_start(&session, 41u) ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);
    assert(avic_mstp_worker_configure(&session, 42u, &config, 10u, 100u,
           NULL, NULL) == AVIC_MSTP_SESSION_STALE_GENERATION);
    assert(avic_mstp_worker_configure(&session, 41u, &config, 10u, 100u,
           NULL, NULL) == AVIC_MSTP_SESSION_CONFIG_REJECTED);
    assert(avic_mstp_worker_stop_prepare(&session, 41u,
           "not-a-lifecycle-attempt") ==
           AVIC_MSTP_SESSION_INVALID_STOP_ATTEMPT);
    assert(avic_mstp_worker_stop_ack_sent(&session, 41u) ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);
    assert(avic_mstp_worker_supervisor_eof(&session, 41u) ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);
    puts("BACnet MS/TP worker session fail-closed tests passed");
    return 0;
}
#else
#include <errno.h>
#include <fcntl.h>
#include <pty.h>
#include <unistd.h>

int main(void)
{
    avic_mstp_worker_session session;
    avic_mstp_config config;
    int master;
    int slave;
    char *slave_name;

    memset(&session, 0, sizeof(session));
    memset(&config, 0, sizeof(config));
    (void)unsetenv("AVIC_WORKER_SERIAL_FD");

    assert(avic_mstp_worker_initialize(&session, 41u) == AVIC_MSTP_SESSION_OK);
    assert(session.state == AVIC_MSTP_SESSION_INITIALIZED);
    assert(avic_mstp_worker_start(&session, 41u) ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);
    assert(avic_mstp_worker_configure(&session, 42u, &config, 10u, 100u,
           NULL, NULL) == AVIC_MSTP_SESSION_STALE_GENERATION);
    assert(avic_mstp_worker_configure(&session, 41u, &config, 10u, 100u,
           NULL, NULL) == AVIC_MSTP_SESSION_CONFIG_REJECTED);
    assert(session.state == AVIC_MSTP_SESSION_INITIALIZED);
    assert(avic_mstp_worker_stop(&session, 41u,
           "not-a-lifecycle-attempt") ==
           AVIC_MSTP_SESSION_INVALID_STOP_ATTEMPT);
    assert(avic_mstp_worker_stop_prepare(&session, 42u,
           "01234567-89ab-cdef-0123-456789abcdef") ==
           AVIC_MSTP_SESSION_STALE_GENERATION);

    master = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC);
    assert(master >= 0);
    assert(grantpt(master) == 0);
    assert(unlockpt(master) == 0);
    slave_name = ptsname(master);
    assert(slave_name != NULL);
    slave = openat(AT_FDCWD, slave_name, O_RDWR | O_NOCTTY | O_CLOEXEC);
    assert(slave >= 0);
    assert(dup2(slave, 198) == 198);
    assert(setenv("AVIC_WORKER_SERIAL_FD", "198", 1) == 0);

    config.baud_rate = 38400u;
    config.node_role = AVIC_MSTP_NODE_MASTER;
    config.station_mac = 5u;
    config.remote_station_mac = 6u;
    config.max_master = 127u;
    config.max_info_frames = 4u;
    config.data_bits = 8u;
    config.stop_bits = 1u;
    config.parity = 'N';
    config.direction_control = AVIC_MSTP_DIRECTION_NONE;

    assert(avic_mstp_worker_configure(&session, 41u, &config, 20u, 100u,
           NULL, NULL) == AVIC_MSTP_SESSION_OK);
    assert(session.state == AVIC_MSTP_SESSION_CONFIGURED);
    assert(session.serial_adopted && session.loop_initialized);
    assert(avic_mstp_worker_step(&session, 42u, 1u) ==
           AVIC_MSTP_LOOP_INVALID_ARGUMENT);
    assert(avic_mstp_worker_start(&session, 41u) == AVIC_MSTP_SESSION_OK);
    assert(session.state == AVIC_MSTP_SESSION_READY);
    assert(avic_mstp_worker_step(&session, 41u, 1u) == AVIC_MSTP_LOOP_IDLE);
    assert(avic_mstp_worker_stop(&session, 42u,
           "01234567-89ab-cdef-0123-456789abcdef") ==
           AVIC_MSTP_SESSION_STALE_GENERATION);
    assert(session.state == AVIC_MSTP_SESSION_READY);
    assert(avic_mstp_worker_stop_prepare(&session, 41u,
           "01234567-89ab-cdef-0123-456789abcdef") == AVIC_MSTP_SESSION_OK);
    assert(session.state == AVIC_MSTP_SESSION_STOPPING);
    assert(avic_mstp_worker_step(&session, 41u, 1u) ==
           AVIC_MSTP_LOOP_INVALID_ARGUMENT);
    assert(avic_mstp_worker_stop_ack_sent(&session, 41u) == AVIC_MSTP_SESSION_OK);
    assert(session.state == AVIC_MSTP_SESSION_WAIT_SUPERVISOR_EOF);
    assert(avic_mstp_worker_stop_ack_sent(&session, 41u) ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);
    assert(avic_mstp_worker_supervisor_eof(&session, 41u) == AVIC_MSTP_SESSION_OK);
    assert(session.state == AVIC_MSTP_SESSION_STOPPED);
    assert(avic_mstp_worker_supervisor_eof_timeout(&session, 41u) ==
           AVIC_MSTP_SESSION_INVALID_TRANSITION);
    assert(!session.serial_adopted && !session.loop_initialized);
    assert(fcntl(198, F_GETFD) == -1 && errno == EBADF); /* Worker copy closed. */
    assert(fcntl(slave, F_GETFD) >= 0); /* Supervisor copy/lease remains alive. */

    close(198);
    close(slave);
    close(master);
    puts("BACnet MS/TP worker session lifecycle PTY tests passed");
    return 0;
}
#endif
