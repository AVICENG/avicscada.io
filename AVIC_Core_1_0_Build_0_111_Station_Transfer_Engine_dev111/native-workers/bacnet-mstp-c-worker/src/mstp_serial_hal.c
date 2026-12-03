#define _DEFAULT_SOURCE
#include "mstp_serial_hal.h"

#include <errno.h>
#include <limits.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <fcntl.h>
#include <poll.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
#include <sys/ioctl.h>
#ifdef __linux__
#include <linux/serial.h>
#endif
#endif

enum { RTS_NONE = 0, RTS_ACTIVE_HIGH = 1, RTS_ACTIVE_LOW = 2, RTS_KERNEL_RS485 = 3 };

static int parse_rts(const char *mode, int *value)
{
    if (!value) return 0;
    if (!mode || strcmp(mode, "none") == 0) {
        *value = RTS_NONE;
        return 1;
    }
    if (strcmp(mode, "active_high") == 0) {
        *value = RTS_ACTIVE_HIGH;
        return 1;
    }
    if (strcmp(mode, "active_low") == 0) {
        *value = RTS_ACTIVE_LOW;
        return 1;
    }
    if (strcmp(mode, "kernel_rs485") == 0) {
        *value = RTS_KERNEL_RS485;
        return 1;
    }
    return 0;
}

static int supported_baud(int baud)
{
    switch (baud) {
    case 9600: case 19200: case 38400: case 57600: case 76800: case 115200:
        return 1;
    default:
        return 0;
    }
}

#ifndef _WIN32
static int enable_kernel_rs485(int fd)
{
#if defined(__linux__) && defined(TIOCSRS485) && defined(TIOCGRS485)
    struct serial_rs485 requested;
    struct serial_rs485 active;
    memset(&requested, 0, sizeof(requested));
    requested.flags = SER_RS485_ENABLED | SER_RS485_RTS_ON_SEND;
    if (ioctl(fd, TIOCSRS485, &requested) != 0) return 0;
    memset(&active, 0, sizeof(active));
    if (ioctl(fd, TIOCGRS485, &active) != 0) return 0;
    if ((active.flags & SER_RS485_ENABLED) == 0u) {
        errno = ENOTSUP;
        return 0;
    }
    return 1;
#else
    (void)fd;
    errno = ENOTSUP;
    return 0;
#endif
}

static speed_t baud_constant(int baud)
{
    switch (baud) {
    case 9600: return B9600;
    case 19200: return B19200;
    case 38400: return B38400;
#ifdef B76800
    case 76800: return B76800;
#endif
    case 57600: return B57600;
    case 115200: return B115200;
    default: return (speed_t)0;
    }
}
#endif

int avic_mstp_serial_open(avic_mstp_serial *serial, int baud_rate,
                          const char *rts_mode)
{
    if (!serial || !supported_baud(baud_rate)) {
        errno = EINVAL;
        return 0;
    }
    memset(serial, 0, sizeof(*serial));
#ifdef _WIN32
    serial->handle = NULL;
#else
    serial->fd = -1;
#endif
    int rts = RTS_NONE;
    if (!parse_rts(rts_mode, &rts)) {
        errno = EINVAL;
        return 0;
    }

#ifdef _WIN32
    if (rts == RTS_KERNEL_RS485) {
        errno = ENOTSUP;
        return 0;
    }
    const char *raw = getenv("AVIC_WORKER_SERIAL_HANDLE");
    if (!raw || !*raw) {
        errno = ENODEV;
        return 0;
    }
    char *end = NULL;
    unsigned long long parsed = _strtoui64(raw, &end, 10);
    if (!end || *end != '\0' || parsed == 0) {
        errno = EINVAL;
        return 0;
    }
    HANDLE handle = (HANDLE)(uintptr_t)parsed;
    DWORD flags = 0;
    if (!GetHandleInformation(handle, &flags)) {
        errno = EBADF;
        return 0;
    }
    DCB dcb;
    memset(&dcb, 0, sizeof(dcb));
    dcb.DCBlength = sizeof(dcb);
    if (!GetCommState(handle, &dcb)) {
        errno = EIO;
        return 0;
    }
    dcb.BaudRate = (DWORD)baud_rate;
    dcb.ByteSize = 8;
    dcb.Parity = NOPARITY;
    dcb.StopBits = ONESTOPBIT;
    dcb.fBinary = TRUE;
    dcb.fParity = FALSE;
    dcb.fOutxCtsFlow = FALSE;
    dcb.fOutxDsrFlow = FALSE;
    dcb.fDtrControl = DTR_CONTROL_DISABLE;
    dcb.fRtsControl = RTS_CONTROL_DISABLE;
    if (!SetCommState(handle, &dcb)) {
        errno = EIO;
        return 0;
    }
    COMMTIMEOUTS timeouts;
    memset(&timeouts, 0, sizeof(timeouts));
    timeouts.ReadIntervalTimeout = MAXDWORD;
    timeouts.ReadTotalTimeoutMultiplier = 0;
    timeouts.ReadTotalTimeoutConstant = 0;
    timeouts.WriteTotalTimeoutMultiplier = 0;
    timeouts.WriteTotalTimeoutConstant = 0;
    if (!SetCommTimeouts(handle, &timeouts) || !PurgeComm(handle, PURGE_RXCLEAR | PURGE_TXCLEAR)) {
        errno = EIO;
        return 0;
    }
    serial->handle = handle;
#else
    const char *raw = getenv("AVIC_WORKER_SERIAL_FD");
    if (!raw || !*raw) raw = "198";
    char *end = NULL;
    long parsed = strtol(raw, &end, 10);
    if (!end || *end != '\0' || parsed < 0 || parsed > INT_MAX) {
        errno = EINVAL;
        return 0;
    }
    int fd = (int)parsed;
    int flags = fcntl(fd, F_GETFD);
    if (flags < 0 || !isatty(fd)) {
        errno = EBADF;
        return 0;
    }
    if (fcntl(fd, F_SETFD, flags | FD_CLOEXEC) != 0) return 0;
    int status_flags = fcntl(fd, F_GETFL);
    if (status_flags < 0 || fcntl(fd, F_SETFL, status_flags | O_NONBLOCK) != 0)
        return 0;
    struct termios options;
    if (tcgetattr(fd, &options) != 0) return 0;
    cfmakeraw(&options);
    options.c_cflag &= (tcflag_t)~(CSIZE | PARENB | CSTOPB);
    options.c_cflag |= (tcflag_t)(CS8 | CLOCAL | CREAD);
#ifdef CRTSCTS
    options.c_cflag &= (tcflag_t)~CRTSCTS;
#endif
    speed_t speed = baud_constant(baud_rate);
    if (speed == (speed_t)0 || cfsetispeed(&options, speed) != 0 ||
        cfsetospeed(&options, speed) != 0 || tcsetattr(fd, TCSANOW, &options) != 0)
        return 0;
    if (tcflush(fd, TCIOFLUSH) != 0) return 0;
    if (rts == RTS_KERNEL_RS485 && !enable_kernel_rs485(fd)) return 0;
    serial->fd = fd;
#endif
    serial->baud_rate = baud_rate;
    serial->rts_mode = rts;
    serial->configured = 1;
    if (rts != RTS_NONE && !avic_mstp_serial_set_tx(serial, 0)) {
        avic_mstp_serial_close(serial);
        return 0;
    }
    return 1;
}

void avic_mstp_serial_close(avic_mstp_serial *serial)
{
    if (!serial) return;
    /*
     * Close only this process's inherited duplicate. Rust Supervisor retains
     * its independently owned handle and serial lease until OS reap.
     */
#ifdef _WIN32
    if (serial->handle != NULL && serial->handle != INVALID_HANDLE_VALUE)
        (void)CloseHandle((HANDLE)serial->handle);
    serial->handle = NULL;
#else
    if (serial->fd >= 0) (void)close(serial->fd);
    serial->fd = -1;
#endif
    serial->configured = 0;
}

int avic_mstp_serial_set_tx(avic_mstp_serial *serial, int enabled)
{
    if (!serial || !serial->configured) {
        errno = EINVAL;
        return 0;
    }
    if (serial->rts_mode == RTS_NONE || serial->rts_mode == RTS_KERNEL_RS485) return 1;
    int assert_rts = (serial->rts_mode == RTS_ACTIVE_HIGH) ? !!enabled : !enabled;
#ifdef _WIN32
    if (!(assert_rts ? EscapeCommFunction((HANDLE)serial->handle, SETRTS)
                     : EscapeCommFunction((HANDLE)serial->handle, CLRRTS))) {
        errno = EIO;
        return 0;
    }
#else
    int bits = 0;
    if (ioctl(serial->fd, TIOCMGET, &bits) != 0) return 0;
    if (assert_rts) bits |= TIOCM_RTS;
    else bits &= ~TIOCM_RTS;
    if (ioctl(serial->fd, TIOCMSET, &bits) != 0) return 0;
#endif
    return 1;
}

int avic_mstp_serial_flush_rx(avic_mstp_serial *serial)
{
    if (!serial || !serial->configured) {
        errno = EINVAL;
        return 0;
    }
#ifdef _WIN32
    return PurgeComm((HANDLE)serial->handle, PURGE_RXCLEAR) ? 1 : 0;
#else
    return tcflush(serial->fd, TCIFLUSH) == 0;
#endif
}

#ifdef _WIN32
static long windows_io(avic_mstp_serial *serial, void *buffer, size_t length,
                       int timeout_ms, int write_mode)
{
    if (!serial || !serial->configured || !buffer || length == 0 ||
        length > (size_t)MAXDWORD || timeout_ms < 0) {
        errno = EINVAL;
        return -1;
    }
    HANDLE handle = (HANDLE)serial->handle;
    if (write_mode) {
        COMMTIMEOUTS timeouts;
        if (!GetCommTimeouts(handle, &timeouts)) return -1;
        timeouts.WriteTotalTimeoutMultiplier = 0;
        timeouts.WriteTotalTimeoutConstant = (DWORD)timeout_ms;
        if (!SetCommTimeouts(handle, &timeouts)) return -1;
        DWORD transferred = 0;
        if (!WriteFile(handle, buffer, (DWORD)length, &transferred, NULL)) {
            errno = EIO;
            return -1;
        }
        return (long)transferred;
    }

    /* Read only bytes already received; wait against one monotonic deadline. */
    ULONGLONG deadline = GetTickCount64() + (ULONGLONG)timeout_ms;
    for (;;) {
        DWORD errors = 0;
        COMSTAT status;
        memset(&status, 0, sizeof(status));
        if (!ClearCommError(handle, &errors, &status)) {
            errno = EIO;
            return -1;
        }
        if (errors != 0) {
            errno = EIO;
            return -1;
        }
        if (status.cbInQue > 0) {
            DWORD request = status.cbInQue;
            if ((size_t)request > length) request = (DWORD)length;
            DWORD transferred = 0;
            if (!ReadFile(handle, buffer, request, &transferred, NULL)) {
                errno = EIO;
                return -1;
            }
            if (transferred > 0) return (long)transferred;
        }
        if (GetTickCount64() >= deadline) {
            errno = ETIMEDOUT;
            return -1;
        }
        Sleep(1);
    }
}
#else
static long posix_io(avic_mstp_serial *serial, void *buffer, size_t length,
                     int timeout_ms, int write_mode)
{
    if (!serial || !serial->configured || !buffer || length == 0 || timeout_ms < 0) {
        errno = EINVAL;
        return -1;
    }
    struct timespec start, now;
    if (clock_gettime(CLOCK_MONOTONIC, &start) != 0) return -1;
    for (;;) {
        if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return -1;
        int64_t elapsed = (int64_t)(now.tv_sec - start.tv_sec) * 1000 +
            (int64_t)(now.tv_nsec - start.tv_nsec) / 1000000;
        int remaining = timeout_ms - (int)elapsed;
        if (remaining <= 0) {
            errno = ETIMEDOUT;
            return -1;
        }
        struct pollfd pfd;
        pfd.fd = serial->fd;
        pfd.events = (short)(write_mode ? POLLOUT : POLLIN);
        pfd.revents = 0;
        int ready = poll(&pfd, 1, remaining);
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0) {
            if (ready == 0) errno = ETIMEDOUT;
            return -1;
        }
        if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) {
            errno = EIO;
            return -1;
        }
        ssize_t result = write_mode
            ? write(serial->fd, buffer, length)
            : read(serial->fd, buffer, length);
        if (result < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK))
            continue;
        return (long)result;
    }
}
#endif

static int monotonic_ms(uint64_t *value)
{
    if (!value) return 0;
#ifdef _WIN32
    *value = (uint64_t)GetTickCount64();
    return 1;
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0;
    *value = (uint64_t)now.tv_sec * 1000u + (uint64_t)now.tv_nsec / 1000000u;
    return 1;
#endif
}

static int wait_final_character_guard(avic_mstp_serial *serial, uint64_t deadline)
{
    uint64_t now = 0;
    if (!monotonic_ms(&now)) return 0;
    const uint64_t guard_ms = (10000u + (uint64_t)serial->baud_rate - 1u) /
                              (uint64_t)serial->baud_rate;
    if (now + guard_ms > deadline) {
        errno = ETIMEDOUT;
        return 0;
    }
#ifdef _WIN32
    Sleep((DWORD)(guard_ms == 0u ? 1u : guard_ms));
#else
    struct timespec pause;
    pause.tv_sec = (time_t)(guard_ms / 1000u);
    pause.tv_nsec = (long)((guard_ms % 1000u) * 1000000u);
    while (nanosleep(&pause, &pause) != 0 && errno == EINTR) {}
#endif
    if (!monotonic_ms(&now)) return 0;
    if (now > deadline) {
        errno = ETIMEDOUT;
        return 0;
    }
    return 1;
}

static int wait_transmit_complete(avic_mstp_serial *serial, uint64_t deadline)
{
    for (;;) {
        uint64_t now = 0;
        if (!monotonic_ms(&now)) return 0;
        if (now >= deadline) {
            errno = ETIMEDOUT;
            return 0;
        }
#ifdef _WIN32
        DWORD errors = 0;
        COMSTAT status;
        memset(&status, 0, sizeof(status));
        if (!ClearCommError((HANDLE)serial->handle, &errors, &status) || errors != 0) {
            errno = EIO;
            return 0;
        }
        if (status.cbOutQue == 0u) return wait_final_character_guard(serial, deadline);
        Sleep(1);
#else
#if defined(TIOCOUTQ)
        int queued = 0;
        if (ioctl(serial->fd, TIOCOUTQ, &queued) != 0) return 0;
        if (queued == 0) return wait_final_character_guard(serial, deadline);
        struct timespec pause = {0, 1000000L};
        while (nanosleep(&pause, &pause) != 0 && errno == EINTR) {}
#else
        (void)serial;
        errno = ENOTSUP;
        return 0;
#endif
#endif
    }
}

int avic_mstp_serial_write_frame(avic_mstp_serial *serial,
                                 const uint8_t *frame, size_t length,
                                 int timeout_ms)
{
    if (!serial || !serial->configured || !frame || length == 0u ||
        timeout_ms <= 0) {
        errno = EINVAL;
        return 0;
    }
    uint64_t start = 0;
    if (!monotonic_ms(&start)) return 0;
    const uint64_t deadline = start + (uint64_t)timeout_ms;
    int success = 0;
    if (!avic_mstp_serial_set_tx(serial, 1)) return 0;

    size_t written = 0u;
    while (written < length) {
        uint64_t now = 0;
        if (!monotonic_ms(&now) || now >= deadline) {
            errno = ETIMEDOUT;
            goto restore_receive;
        }
        long count = avic_mstp_serial_write(
            serial, frame + written, length - written,
            (int)(deadline - now));
        if (count <= 0) {
            if (count == 0) errno = EIO;
            goto restore_receive;
        }
        written += (size_t)count;
    }
    if (!wait_transmit_complete(serial, deadline)) goto restore_receive;
    success = 1;

restore_receive:
    {
        int saved_errno = errno;
        if (!avic_mstp_serial_set_tx(serial, 0)) {
            success = 0;
            saved_errno = errno;
        }
        if (!success) errno = saved_errno;
    }
    return success;
}

long avic_mstp_serial_read(avic_mstp_serial *serial, uint8_t *buffer,
                           size_t capacity, int timeout_ms)
{
#ifdef _WIN32
    return windows_io(serial, buffer, capacity, timeout_ms, 0);
#else
    return posix_io(serial, buffer, capacity, timeout_ms, 0);
#endif
}

long avic_mstp_serial_write(avic_mstp_serial *serial, const uint8_t *buffer,
                            size_t length, int timeout_ms)
{
#ifdef _WIN32
    return windows_io(serial, (void *)buffer, length, timeout_ms, 1);
#else
    return posix_io(serial, (void *)buffer, length, timeout_ms, 1);
#endif
}
