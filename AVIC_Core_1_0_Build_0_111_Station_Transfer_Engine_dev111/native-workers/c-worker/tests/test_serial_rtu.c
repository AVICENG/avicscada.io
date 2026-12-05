#define _GNU_SOURCE
#define _XOPEN_SOURCE 600
#include "serial_rtu.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
int main(void)
{
    avic_serial_rtu *serial = NULL;
    SetEnvironmentVariableA("AVIC_WORKER_SERIAL_HANDLE", NULL);
    assert(avic_serial_rtu_open_inherited(
        &serial, 9600, 'N', 8, 1, 500, "none") == -1);
    assert(serial == NULL);
    return 0;
}
#else
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <unistd.h>

typedef struct {
    int master_fd;
} responder_args;

static uint16_t crc16(const uint8_t *data, size_t length)
{
    uint16_t crc = 0xFFFFu;
    for (size_t i = 0; i < length; ++i) {
        crc ^= data[i];
        for (unsigned bit = 0; bit < 8; ++bit)
            crc = (uint16_t)((crc >> 1) ^ ((crc & 1u) ? 0xA001u : 0u));
    }
    return crc;
}

static int read_exact(int fd, uint8_t *data, size_t length)
{
    size_t done = 0;
    while (done < length) {
        struct pollfd descriptor = { fd, POLLIN, 0 };
        int ready = poll(&descriptor, 1, 1500);
        if (ready <= 0) return -1;
        ssize_t count = read(fd, data + done, length - done);
        if (count <= 0) return -1;
        done += (size_t)count;
    }
    return 0;
}

static void *respond_to_read_holding_registers(void *opaque)
{
    responder_args *args = (responder_args *)opaque;
    uint8_t request[8];
    assert(read_exact(args->master_fd, request, sizeof(request)) == 0);
    assert(request[0] == 7 && request[1] == 3);
    assert(request[2] == 0 && request[3] == 0);
    assert(request[4] == 0 && request[5] == 1);
    uint16_t request_crc = crc16(request, 6);
    assert(request[6] == (uint8_t)request_crc);
    assert(request[7] == (uint8_t)(request_crc >> 8));

    uint8_t response[7] = { 7, 3, 2, 0x12, 0x34, 0, 0 };
    uint16_t response_crc = crc16(response, 5);
    response[5] = (uint8_t)response_crc;
    response[6] = (uint8_t)(response_crc >> 8);
    size_t sent = 0;
    while (sent < sizeof(response)) {
        ssize_t count = write(args->master_fd, response + sent, sizeof(response) - sent);
        assert(count > 0);
        sent += (size_t)count;
    }
    return NULL;
}

int main(void)
{
    int master = posix_openpt(O_RDWR | O_NOCTTY);
    assert(master >= 0);
    assert(grantpt(master) == 0);
    assert(unlockpt(master) == 0);
    char *slave_name = ptsname(master);
    assert(slave_name != NULL);

    int slave = openat(AT_FDCWD, slave_name, O_RDWR | O_NOCTTY);
    assert(slave >= 0);
    int inherited = dup(slave);
    assert(inherited >= 0);
    char descriptor[32];
    assert(snprintf(descriptor, sizeof(descriptor), "%d", inherited) > 0);
    assert(setenv("AVIC_WORKER_SERIAL_FD", descriptor, 1) == 0);

    avic_serial_rtu *serial = NULL;
    assert(avic_serial_rtu_open_inherited(
        &serial, 9600, 'N', 8, 1, 1500, "none") == 0);
    assert(serial != NULL);
    close(slave);

    responder_args args = { master };
    pthread_t responder;
    assert(pthread_create(&responder, NULL, respond_to_read_holding_registers, &args) == 0);
    uint16_t registers[1] = { 0 };
    assert(avic_serial_rtu_read(serial, 7, 3, 0, 1, NULL, registers) == 1);
    assert(pthread_join(responder, NULL) == 0);
    assert(registers[0] == 0x1234);

    avic_serial_rtu_close(&serial);
    assert(serial == NULL);
    assert(unsetenv("AVIC_WORKER_SERIAL_FD") == 0);
    close(master);
    return 0;
}
#endif
