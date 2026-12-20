#define _DEFAULT_SOURCE
#define _POSIX_C_SOURCE 200809L
#include "mstp_uart_hal.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>

#ifndef AVIC_WORKER_SERIAL_FD
#define AVIC_WORKER_SERIAL_FD "198"
#endif
#define AVIC_SERIAL_FD_NUMBER 198

struct mstp_uart { int fd; };

static int64_t monotonic_ms(void)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return -1;
    return ((int64_t)ts.tv_sec * 1000) + (int64_t)(ts.tv_nsec / 1000000);
}

static mstp_uart_status_t remaining_ms(int64_t deadline, int *out)
{
    int64_t now = monotonic_ms();
    int64_t left;
    if (now < 0) return MSTP_UART_IO_ERROR;
    left = deadline - now;
    if (left <= 0) { *out = 0; return MSTP_UART_TIMEOUT; }
    *out = left > 2147483647LL ? 2147483647 : (int)left;
    return MSTP_UART_OK;
}

static mstp_uart_status_t wait_fd(int fd, short events, int64_t deadline)
{
    struct pollfd pfd;
    pfd.fd = fd;
    pfd.events = events;
    for (;;) {
        int timeout = 0;
        pfd.revents = 0;
        int rc;
        mstp_uart_status_t status = remaining_ms(deadline, &timeout);
        if (status != MSTP_UART_OK) return status;
        rc = poll(&pfd, 1, timeout);
        if (rc == 0) return MSTP_UART_TIMEOUT;
        if (rc < 0) {
            if (errno == EINTR) continue;
            return MSTP_UART_IO_ERROR;
        }
        if (pfd.revents & POLLNVAL) return MSTP_UART_INVALID_HANDLE;
        if (pfd.revents & (POLLHUP | POLLERR)) return MSTP_UART_DISCONNECTED;
        if (pfd.revents & events) return MSTP_UART_OK;
    }
}

static mstp_uart_status_t errno_status(int error)
{
    switch (error) {
    case EIO:
    case ENXIO:
    case ENODEV:
    case ENOENT:
    case EPIPE:
        return MSTP_UART_DISCONNECTED;
    case EBADF:
        return MSTP_UART_INVALID_HANDLE;
    default:
        return MSTP_UART_IO_ERROR;
    }
}

mstp_uart_status_t mstp_uart_attach_inherited(mstp_uart_t **out_uart)
{
    const char *value;
    char *end = NULL;
    long parsed;
    int flags;
    struct termios current;
    mstp_uart_t *uart;

    if (!out_uart) return MSTP_UART_INVALID_ARGUMENT;
    *out_uart = NULL;
    value = getenv("AVIC_WORKER_SERIAL_FD");
    if (!value || value[0] == '\0') return MSTP_UART_INVALID_HANDLE;
    for (end = (char *)value; *end != '\0'; ++end) {
        if (*end < '0' || *end > '9') return MSTP_UART_INVALID_HANDLE;
    }
    errno = 0;
    parsed = strtol(value, &end, 10);
    if (errno != 0 || !end || *end != '\0' || parsed < 3 ||
        parsed != AVIC_SERIAL_FD_NUMBER) return MSTP_UART_INVALID_HANDLE;
    if (isatty((int)parsed) != 1) return MSTP_UART_INVALID_HANDLE;
    if (tcgetattr((int)parsed, &current) != 0) return MSTP_UART_INVALID_HANDLE;
    flags = fcntl((int)parsed, F_GETFL);
    if (flags < 0 || (flags & O_NONBLOCK) == 0) return MSTP_UART_INVALID_HANDLE;
    if (fcntl((int)parsed, F_SETFD, FD_CLOEXEC) != 0) return MSTP_UART_IO_ERROR;

    uart = (mstp_uart_t *)calloc(1u, sizeof(*uart));
    if (!uart) return MSTP_UART_NO_MEMORY;
    uart->fd = (int)parsed;
    *out_uart = uart;
    return MSTP_UART_OK;
}

static int baud_constant(uint32_t baud, speed_t *speed)
{
    switch (baud) {
    case 9600u: *speed = B9600; return 1;
    case 19200u: *speed = B19200; return 1;
    case 38400u: *speed = B38400; return 1;
    case 57600u: *speed = B57600; return 1;
#ifdef B76800
    case 76800u: *speed = B76800; return 1;
#endif
    case 115200u: *speed = B115200; return 1;
    default: return 0;
    }
}

mstp_uart_status_t mstp_uart_configure(
    mstp_uart_t *uart, uint32_t baud_rate, uint8_t data_bits,
    uint8_t stop_bits, char parity)
{
    struct termios tio;
    speed_t speed;
    if (!uart || uart->fd < 0) return MSTP_UART_INVALID_HANDLE;
    if (data_bits != 8u || stop_bits != 1u || parity != 'N' ||
        !baud_constant(baud_rate, &speed)) return MSTP_UART_CONFIG_ERROR;
    if (tcgetattr(uart->fd, &tio) != 0) return errno_status(errno);

    tio.c_iflag = IGNPAR;
    tio.c_oflag = 0;
    tio.c_lflag = 0;
    tio.c_cflag &= (tcflag_t)~(CSIZE | PARENB | PARODD | CSTOPB);
#ifdef CRTSCTS
    tio.c_cflag &= (tcflag_t)~CRTSCTS;
#endif
    tio.c_cflag |= (tcflag_t)(CS8 | CLOCAL | CREAD);
    tio.c_cc[VMIN] = 0;
    tio.c_cc[VTIME] = 0;
    if (cfsetispeed(&tio, speed) != 0 || cfsetospeed(&tio, speed) != 0)
        return MSTP_UART_CONFIG_ERROR;
    if (tcsetattr(uart->fd, TCSANOW, &tio) != 0) return errno_status(errno);
    return MSTP_UART_OK;
}

mstp_uart_status_t mstp_uart_read_exact_timeout(
    mstp_uart_t *uart, uint8_t *buffer, size_t length,
    uint32_t timeout_ms, size_t *bytes_read)
{
    int64_t now, deadline;
    size_t offset = 0u;
    if (bytes_read) *bytes_read = 0u;
    if (!uart || uart->fd < 0) return MSTP_UART_INVALID_HANDLE;
    if ((!buffer && length != 0u) || !bytes_read) return MSTP_UART_INVALID_ARGUMENT;
    if (length == 0u) return MSTP_UART_OK;
    now = monotonic_ms();
    if (now < 0) return MSTP_UART_IO_ERROR;
    deadline = now + (int64_t)timeout_ms;
    while (offset < length) {
        ssize_t count;
        mstp_uart_status_t status = wait_fd(uart->fd, POLLIN, deadline);
        if (status != MSTP_UART_OK) { *bytes_read = offset; return status; }
        count = read(uart->fd, buffer + offset, length - offset);
        if (count > 0) { offset += (size_t)count; continue; }
        if (count == 0) { *bytes_read = offset; return MSTP_UART_DISCONNECTED; }
        if (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK) continue;
        *bytes_read = offset;
        return errno_status(errno);
    }
    *bytes_read = offset;
    return MSTP_UART_OK;
}

mstp_uart_status_t mstp_uart_write_all(
    mstp_uart_t *uart, const uint8_t *buffer, size_t length,
    uint32_t timeout_ms, size_t *bytes_written)
{
    int64_t now, deadline;
    size_t offset = 0u;
    if (bytes_written) *bytes_written = 0u;
    if (!bytes_written) return MSTP_UART_INVALID_ARGUMENT;
    if (!uart || uart->fd < 0) return MSTP_UART_INVALID_HANDLE;
    if (!buffer && length != 0u) return MSTP_UART_INVALID_ARGUMENT;
    if (length == 0u) return MSTP_UART_OK;
    now = monotonic_ms();
    if (now < 0) return MSTP_UART_IO_ERROR;
    deadline = now + (int64_t)timeout_ms;
    while (offset < length) {
        ssize_t count;
        mstp_uart_status_t status = wait_fd(uart->fd, POLLOUT, deadline);
        if (status != MSTP_UART_OK) {
            *bytes_written = offset;
            return status;
        }
        count = write(uart->fd, buffer + offset, length - offset);
        if (count > 0) { offset += (size_t)count; *bytes_written = offset; continue; }
        if (count == 0) { *bytes_written = offset; return MSTP_UART_DISCONNECTED; }
        if (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK) continue;
        *bytes_written = offset;
        return errno_status(errno);
    }
    *bytes_written = offset;
    return MSTP_UART_OK;
}

mstp_uart_status_t mstp_uart_drain_tx(mstp_uart_t *uart, uint32_t timeout_ms)
{
    int64_t now, deadline;
    if (!uart || uart->fd < 0) return MSTP_UART_INVALID_HANDLE;
    now = monotonic_ms();
    if (now < 0) return MSTP_UART_IO_ERROR;
    deadline = now + (int64_t)timeout_ms;
    for (;;) {
        int queued = 0;
        int wait_ms = 0;
        mstp_uart_status_t status;
        if (ioctl(uart->fd, TIOCOUTQ, &queued) != 0) return errno_status(errno);
        if (queued == 0) return MSTP_UART_OK;
        status = remaining_ms(deadline, &wait_ms);
        if (status != MSTP_UART_OK) return status;
        {
            struct pollfd pfd;
            int rc;
            pfd.fd = uart->fd;
            pfd.events = 0;
            pfd.revents = 0;
            rc = poll(&pfd, 1, wait_ms > 1 ? 1 : wait_ms);
            if (rc < 0 && errno != EINTR) return errno_status(errno);
            if (pfd.revents & POLLNVAL) return MSTP_UART_INVALID_HANDLE;
            if (pfd.revents & (POLLHUP | POLLERR)) return MSTP_UART_DISCONNECTED;
        }
    }
}

void mstp_uart_close(mstp_uart_t *uart)
{
    if (!uart) return;
    if (uart->fd >= 0) (void)close(uart->fd);
    free(uart);
}

const char *mstp_uart_status_string(mstp_uart_status_t status)
{
    switch (status) {
    case MSTP_UART_OK: return "ok";
    case MSTP_UART_TIMEOUT: return "timeout";
    case MSTP_UART_DISCONNECTED: return "disconnected";
    case MSTP_UART_INVALID_HANDLE: return "invalid_handle";
    case MSTP_UART_IO_ERROR: return "io_error";
    case MSTP_UART_CONFIG_ERROR: return "config_error";
    case MSTP_UART_INVALID_ARGUMENT: return "invalid_argument";
    case MSTP_UART_NO_MEMORY: return "no_memory";
    default: return "unknown_status";
    }
}
