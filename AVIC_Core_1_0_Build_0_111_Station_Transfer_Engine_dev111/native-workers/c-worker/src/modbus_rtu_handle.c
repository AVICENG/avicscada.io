#define _DEFAULT_SOURCE
#define _POSIX_C_SOURCE 200809L
#include "modbus_rtu_handle.h"

#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#else
#include <fcntl.h>
#include <poll.h>
#include <termios.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <time.h>
#endif

static uint16_t rtu_crc16(const uint8_t *data, size_t length) {
    uint16_t crc = 0xFFFFu;
    for (size_t i = 0; i < length; ++i) {
        crc ^= data[i];
        for (unsigned bit = 0; bit < 8; ++bit)
            crc = (crc & 1u) ? (uint16_t)((crc >> 1) ^ 0xA001u) : (uint16_t)(crc >> 1);
    }
    return crc;
}

static int valid_settings(int baud, char parity, int data_bits, int stop_bits,
                          int timeout_ms, const char *rts_mode) {
    return (baud == 1200 || baud == 2400 || baud == 4800 || baud == 9600
        || baud == 19200 || baud == 38400 || baud == 57600 || baud == 115200)
        && (parity == 'N' || parity == 'E' || parity == 'O')
        && data_bits >= 5 && data_bits <= 8
        && (stop_bits == 1 || stop_bits == 2)
        && timeout_ms >= 100 && timeout_ms <= 10000
        && rts_mode && (strcmp(rts_mode, "none") == 0
            || strcmp(rts_mode, "up") == 0 || strcmp(rts_mode, "down") == 0);
}

#ifdef _WIN32
static int configure_windows(HANDLE handle, int baud, char parity,
                             int data_bits, int stop_bits, int timeout_ms) {
    DCB dcb;
    memset(&dcb, 0, sizeof(dcb));
    dcb.DCBlength = sizeof(dcb);
    if (!GetCommState(handle, &dcb)) return 0;
    dcb.BaudRate = (DWORD)baud;
    dcb.ByteSize = (BYTE)data_bits;
    dcb.Parity = parity == 'E' ? EVENPARITY : (parity == 'O' ? ODDPARITY : NOPARITY);
    dcb.StopBits = stop_bits == 2 ? TWOSTOPBITS : ONESTOPBIT;
    dcb.fBinary = TRUE;
    dcb.fParity = parity != 'N';
    dcb.fOutxCtsFlow = FALSE;
    dcb.fOutxDsrFlow = FALSE;
    dcb.fDtrControl = DTR_CONTROL_DISABLE;
    dcb.fDsrSensitivity = FALSE;
    dcb.fTXContinueOnXoff = TRUE;
    dcb.fOutX = FALSE;
    dcb.fInX = FALSE;
    dcb.fRtsControl = RTS_CONTROL_DISABLE;
    dcb.fAbortOnError = FALSE;
    if (!SetCommState(handle, &dcb)) return 0;
    COMMTIMEOUTS timeouts;
    memset(&timeouts, 0, sizeof(timeouts));
    timeouts.ReadIntervalTimeout = 0;
    timeouts.ReadTotalTimeoutConstant = (DWORD)timeout_ms;
    timeouts.WriteTotalTimeoutConstant = (DWORD)timeout_ms;
    if (!SetCommTimeouts(handle, &timeouts)) return 0;
    return PurgeComm(handle, PURGE_RXCLEAR | PURGE_TXCLEAR) != 0;
}
#else
static int baud_constant(int baud, speed_t *speed) {
    switch (baud) {
        case 1200: *speed = B1200; return 1;
        case 2400: *speed = B2400; return 1;
        case 4800: *speed = B4800; return 1;
        case 9600: *speed = B9600; return 1;
        case 19200: *speed = B19200; return 1;
        case 38400: *speed = B38400; return 1;
#ifdef B57600
        case 57600: *speed = B57600; return 1;
#endif
#ifdef B115200
        case 115200: *speed = B115200; return 1;
#endif
        default: return 0;
    }
}

static int configure_posix(int fd, int baud, char parity,
                           int data_bits, int stop_bits) {
    struct termios options;
    speed_t speed;
    if (!baud_constant(baud, &speed) || tcgetattr(fd, &options) != 0) return 0;
    cfmakeraw(&options);
    options.c_cflag &= ~(CSIZE | PARENB | PARODD | CSTOPB);
    options.c_cflag |= CLOCAL | CREAD;
    options.c_cflag |= data_bits == 5 ? CS5 : data_bits == 6 ? CS6
                     : data_bits == 7 ? CS7 : CS8;
    if (parity != 'N') {
        options.c_cflag |= PARENB;
        if (parity == 'O') options.c_cflag |= PARODD;
    }
    if (stop_bits == 2) options.c_cflag |= CSTOPB;
#ifdef CRTSCTS
    options.c_cflag &= ~CRTSCTS;
#endif
    options.c_cc[VMIN] = 0;
    options.c_cc[VTIME] = 0;
    if (cfsetispeed(&options, speed) != 0 || cfsetospeed(&options, speed) != 0)
        return 0;
    return tcsetattr(fd, TCSANOW, &options) == 0 && tcflush(fd, TCIOFLUSH) == 0;
}
#endif

static int monotonic_milliseconds(uint64_t *value) {
    if (!value) return 0;
#ifdef _WIN32
    *value = (uint64_t)GetTickCount64();
    return 1;
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return 0;
    *value = (uint64_t)now.tv_sec * 1000u
        + (uint64_t)now.tv_nsec / 1000000u;
    return 1;
#endif
}

int avic_rtu_handle_open(avic_rtu_handle_t *serial, int baud_rate, char parity,
                         int data_bits, int stop_bits, int timeout_ms,
                         const char *rts_mode) {
    if (!serial || !valid_settings(baud_rate, parity, data_bits, stop_bits,
                                   timeout_ms, rts_mode)) {
        errno = EINVAL;
        return 0;
    }
    memset(serial, 0, sizeof(*serial));
#ifdef _WIN32
    serial->handle = NULL;
    const char *raw = getenv("AVIC_WORKER_SERIAL_HANDLE");
    if (!raw || !*raw) { errno = EBADF; return 0; }
    char *end = NULL;
    unsigned long long value = _strtoui64(raw, &end, 10);
    if (!end || *end != '\0' || value == 0) { errno = EBADF; return 0; }
    HANDLE handle = (HANDLE)(uintptr_t)value;
    DWORD flags = 0;
    if (!GetHandleInformation(handle, &flags)) { errno = EBADF; return 0; }
    if (!configure_windows(handle, baud_rate, parity, data_bits, stop_bits, timeout_ms)) {
        CloseHandle(handle);
        errno = EIO;
        return 0;
    }
    serial->handle = handle;
#else
    serial->fd = -1;
    const char *raw = getenv("AVIC_WORKER_SERIAL_FD");
    if (!raw || strcmp(raw, "198") != 0) { errno = EBADF; return 0; }
    int fd = 198;
    int flags = fcntl(fd, F_GETFD);
    if (flags < 0) { errno = EBADF; return 0; }
    if (!isatty(fd)) { close(fd); errno = EBADF; return 0; }
    if (fcntl(fd, F_SETFD, flags | FD_CLOEXEC) != 0) {
        close(fd);
        return 0;
    }
    int status_flags = fcntl(fd, F_GETFL);
    if (status_flags >= 0) (void)fcntl(fd, F_SETFL, status_flags | O_NONBLOCK);
    if (!configure_posix(fd, baud_rate, parity, data_bits, stop_bits)) {
        close(fd);
        errno = EIO;
        return 0;
    }
    serial->fd = fd;
#endif
    serial->baud_rate = baud_rate;
    serial->parity = parity;
    serial->data_bits = data_bits;
    serial->stop_bits = stop_bits;
    serial->timeout_ms = timeout_ms;
    (void)snprintf(serial->rts_mode, sizeof(serial->rts_mode), "%s", rts_mode);
    serial->configured = 1;
    return 1;
}

#ifdef _WIN32
static int serial_write_all(avic_rtu_handle_t *serial, const uint8_t *data, size_t length) {
    size_t offset = 0;
    while (offset < length) {
        DWORD written = 0;
        DWORD chunk = (DWORD)(length - offset);
        if (!WriteFile((HANDLE)serial->handle, data + offset, chunk, &written, NULL)
            || written == 0) return 0;
        offset += written;
    }
    return FlushFileBuffers((HANDLE)serial->handle) != 0;
}
static int serial_read_exact(avic_rtu_handle_t *serial, uint8_t *data,
                             size_t length, uint64_t deadline_ms) {
    size_t offset = 0;
    while (offset < length) {
        uint64_t now_ms = 0;
        if (!monotonic_milliseconds(&now_ms)) return 0;
        if (now_ms >= deadline_ms) { errno = ETIMEDOUT; return 0; }
        uint64_t remaining_ms = deadline_ms - now_ms;
        COMMTIMEOUTS timeouts;
        if (!GetCommTimeouts((HANDLE)serial->handle, &timeouts)) return 0;
        timeouts.ReadIntervalTimeout = 0;
        timeouts.ReadTotalTimeoutMultiplier = 0;
        timeouts.ReadTotalTimeoutConstant = (DWORD)(remaining_ms > MAXDWORD
            ? MAXDWORD : remaining_ms);
        if (!SetCommTimeouts((HANDLE)serial->handle, &timeouts)) return 0;
        DWORD got = 0;
        if (!ReadFile((HANDLE)serial->handle, data + offset,
                      (DWORD)(length - offset), &got, NULL)) return 0;
        if (got) offset += got;
        else {
            if (!monotonic_milliseconds(&now_ms)) return 0;
            if (now_ms >= deadline_ms) { errno = ETIMEDOUT; return 0; }
        }
    }
    return 1;
}
static int serial_set_rts(avic_rtu_handle_t *serial, int asserted) {
    if (strcmp(serial->rts_mode, "none") == 0) return 1;
    int level = strcmp(serial->rts_mode, "up") == 0 ? asserted : !asserted;
    return EscapeCommFunction((HANDLE)serial->handle, level ? SETRTS : CLRRTS) != 0;
}
#else
static int serial_wait(int fd, short events, int timeout_ms) {
    struct pollfd pfd = { fd, events, 0 };
    int result;
    do { result = poll(&pfd, 1, timeout_ms); } while (result < 0 && errno == EINTR);
    if (result <= 0) {
        if (result == 0) errno = ETIMEDOUT;
        return 0;
    }
    if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) { errno = EIO; return 0; }
    return (pfd.revents & events) != 0;
}
static int serial_write_all(avic_rtu_handle_t *serial, const uint8_t *data, size_t length) {
    size_t offset = 0;
    while (offset < length) {
        if (!serial_wait(serial->fd, POLLOUT, serial->timeout_ms)) return 0;
        ssize_t written = write(serial->fd, data + offset, length - offset);
        if (written < 0 && errno == EINTR) continue;
        if (written <= 0) return 0;
        offset += (size_t)written;
    }
    return tcdrain(serial->fd) == 0;
}
static int serial_read_exact(avic_rtu_handle_t *serial, uint8_t *data,
                             size_t length, uint64_t deadline_ms) {
    size_t offset = 0;
    while (offset < length) {
        uint64_t now_ms = 0;
        if (!monotonic_milliseconds(&now_ms)) return 0;
        if (now_ms >= deadline_ms) { errno = ETIMEDOUT; return 0; }
        uint64_t remaining_ms = deadline_ms - now_ms;
        int remaining = remaining_ms > (uint64_t)INT_MAX
            ? INT_MAX : (int)remaining_ms;
        if (!serial_wait(serial->fd, POLLIN, remaining)) {
            errno = ETIMEDOUT;
            return 0;
        }
        ssize_t got = read(serial->fd, data + offset, length - offset);
        if (got < 0 && errno == EINTR) continue;
        if (got < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        if (got <= 0) { errno = EIO; return 0; }
        offset += (size_t)got;
    }
    return 1;
}
static int serial_set_rts(avic_rtu_handle_t *serial, int asserted) {
    if (strcmp(serial->rts_mode, "none") == 0) return 1;
#ifdef TIOCM_RTS
    int bits = 0;
    if (ioctl(serial->fd, TIOCMGET, &bits) != 0) return 0;
    int level = strcmp(serial->rts_mode, "up") == 0 ? asserted : !asserted;
    if (level) bits |= TIOCM_RTS; else bits &= ~TIOCM_RTS;
    return ioctl(serial->fd, TIOCMSET, &bits) == 0;
#else
    (void)asserted;
    errno = ENOTSUP;
    return 0;
#endif
}
#endif

int avic_rtu_read(avic_rtu_handle_t *serial, int unit_id, int function,
                  int address, int count, uint16_t *registers,
                  uint8_t *bits, char *error, unsigned long error_size) {
    if (!serial || !serial->configured || unit_id < 1 || unit_id > 247
        || function < 1 || function > 4 || address < 0 || address > 65535
        || count < 1 || address + count > 65536
        || ((function <= 2) ? (count > 2000 || !bits) : (count > 125 || !registers))) {
        errno = EINVAL;
        if (error && error_size) (void)snprintf(error, error_size, "invalid RTU request");
        return 0;
    }
    uint8_t request[8] = {
        (uint8_t)unit_id, (uint8_t)function,
        (uint8_t)((unsigned)address >> 8), (uint8_t)address,
        (uint8_t)((unsigned)count >> 8), (uint8_t)count, 0, 0
    };
    uint16_t crc = rtu_crc16(request, 6);
    request[6] = (uint8_t)crc;
    request[7] = (uint8_t)(crc >> 8);
#ifdef _WIN32
    PurgeComm((HANDLE)serial->handle, PURGE_RXCLEAR | PURGE_TXCLEAR);
#else
    (void)tcflush(serial->fd, TCIFLUSH);
#endif
    if (!serial_set_rts(serial, 1) || !serial_write_all(serial, request, sizeof(request))) {
        (void)serial_set_rts(serial, 0);
        if (error && error_size) (void)snprintf(error, error_size, "RTU transmit failed");
        return 0;
    }
    if (!serial_set_rts(serial, 0)) {
        if (error && error_size) (void)snprintf(error, error_size, "RTS direction release failed");
        return 0;
    }

    uint64_t response_deadline_ms = 0;
    if (!monotonic_milliseconds(&response_deadline_ms)) {
        if (error && error_size) (void)snprintf(error, error_size, "RTU monotonic clock unavailable");
        return 0;
    }
    response_deadline_ms += (uint64_t)serial->timeout_ms;
    uint8_t header[3];
    if (!serial_read_exact(serial, header, sizeof(header), response_deadline_ms)) {
        if (error && error_size) (void)snprintf(error, error_size, "RTU response header timeout/read failure");
        return 0;
    }
    if (header[0] != (uint8_t)unit_id) {
        errno = EPROTO;
        if (error && error_size) (void)snprintf(error, error_size, "RTU response Unit ID mismatch");
        return 0;
    }
    if (header[1] == (uint8_t)(function | 0x80u)) {
        uint8_t tail[2];
        uint8_t exception_frame[5];
        if (!serial_read_exact(serial, tail, sizeof(tail), response_deadline_ms)) return 0;
        memcpy(exception_frame, header, sizeof(header));
        memcpy(exception_frame + sizeof(header), tail, sizeof(tail));
        uint16_t exception_crc = (uint16_t)tail[0] | (uint16_t)((uint16_t)tail[1] << 8);
        if (rtu_crc16(exception_frame, 3) != exception_crc) {
            errno = EBADMSG;
            if (error && error_size) (void)snprintf(error, error_size, "RTU exception CRC mismatch");
            return 0;
        }
        errno = EPROTO;
        if (error && error_size) (void)snprintf(error, error_size, "Modbus exception code %u", (unsigned)header[2]);
        return 0;
    }
    size_t expected_bytes = function <= 2 ? (size_t)(count + 7) / 8 : (size_t)count * 2;
    if (header[1] != (uint8_t)function || header[2] != expected_bytes) {
        errno = EPROTO;
        if (error && error_size) (void)snprintf(error, error_size, "RTU response function/byte-count mismatch");
        return 0;
    }
    uint8_t tail[252];
    if (expected_bytes + 2 > sizeof(tail)
        || !serial_read_exact(serial, tail, expected_bytes + 2, response_deadline_ms)) {
        if (error && error_size) (void)snprintf(error, error_size, "RTU response data timeout/read failure");
        return 0;
    }
    uint8_t frame[255];
    memcpy(frame, header, sizeof(header));
    memcpy(frame + sizeof(header), tail, expected_bytes + 2);
    size_t frame_length = sizeof(header) + expected_bytes + 2;
    uint16_t received_crc = (uint16_t)frame[frame_length - 2]
                         | (uint16_t)((uint16_t)frame[frame_length - 1] << 8);
    if (rtu_crc16(frame, frame_length - 2) != received_crc) {
        errno = EBADMSG;
        if (error && error_size) (void)snprintf(error, error_size, "RTU CRC mismatch");
        return 0;
    }
    if (function <= 2) {
        for (int i = 0; i < count; ++i)
            bits[i] = (uint8_t)((tail[i / 8] >> (i % 8)) & 1u);
    } else {
        for (int i = 0; i < count; ++i)
            registers[i] = (uint16_t)((uint16_t)tail[i * 2] << 8) | tail[i * 2 + 1];
    }
    return 1;
}

void avic_rtu_handle_close(avic_rtu_handle_t *serial) {
    if (!serial || !serial->configured) return;
#ifdef _WIN32
    if (serial->handle) CloseHandle((HANDLE)serial->handle);
    serial->handle = NULL;
#else
    if (serial->fd >= 0) close(serial->fd);
    serial->fd = -1;
#endif
    serial->configured = 0;
}
