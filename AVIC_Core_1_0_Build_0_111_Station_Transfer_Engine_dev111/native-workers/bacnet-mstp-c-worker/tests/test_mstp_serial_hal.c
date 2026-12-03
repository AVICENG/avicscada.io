#define _GNU_SOURCE
#define _DEFAULT_SOURCE
#ifdef NDEBUG
#undef NDEBUG
#endif
#include "mstp_serial_hal.h"

#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
int main(void)
{
    avic_mstp_serial serial;
    (void)_putenv_s("AVIC_WORKER_SERIAL_HANDLE", "");
    assert(!avic_mstp_serial_open(&serial, 38400, "kernel_rs485"));
    assert(!avic_mstp_serial_open(&serial, 38400, "none"));
    assert(!serial.configured);
    puts("BACnet MS/TP inherited serial handle fail-closed test passed");
    return 0;
}
#else
#include <fcntl.h>
#include <pty.h>
#include <unistd.h>

int main(void)
{
    avic_mstp_serial serial;
    (void)unsetenv("AVIC_WORKER_SERIAL_FD");
    assert(!avic_mstp_serial_open(&serial, 38400, "none"));
    assert(!serial.configured);
    assert(!avic_mstp_serial_open(&serial, 76800, "none"));
    assert(!serial.configured);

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
    assert(!avic_mstp_serial_open(&serial, 38400, "kernel_rs485"));
    assert(!serial.configured);

    assert(avic_mstp_serial_open(&serial, 38400, "none"));
    assert(serial.configured);
    assert(serial.baud_rate == 38400);

    const uint8_t inbound[] = {0x55, 0xFF, 0x01, 0x02};
    assert(write(master, inbound, sizeof(inbound)) == (ssize_t)sizeof(inbound));
    uint8_t received[sizeof(inbound)] = {0};
    long count = avic_mstp_serial_read(&serial, received, sizeof(received), 100);
    assert(count == (long)sizeof(inbound));
    assert(memcmp(inbound, received, sizeof(inbound)) == 0);
    errno = 0;
    assert(avic_mstp_serial_read(&serial, received, sizeof(received), 20) < 0);
    assert(errno == ETIMEDOUT);

    const uint8_t outbound[] = {0x55, 0xFF, 0x03};
    assert(avic_mstp_serial_write(&serial, outbound, sizeof(outbound), 100) ==
           (long)sizeof(outbound));
    uint8_t echoed[sizeof(outbound)] = {0};
    assert(read(master, echoed, sizeof(echoed)) == (ssize_t)sizeof(echoed));
    assert(memcmp(outbound, echoed, sizeof(outbound)) == 0);

    avic_mstp_serial_close(&serial);
    assert(serial.configured == 0);
    assert(fcntl(198, F_GETFD) >= 0); /* close() never closes Supervisor's lease */
    close(198);
    close(slave);
    close(master);
    puts("BACnet MS/TP inherited PTY serial HAL tests passed");
    return 0;
}
#endif
