#define _POSIX_C_SOURCE 200809L
#include "serial_rtu.h"
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef EPROTO
#define EPROTO EIO
#endif
#ifndef EBADMSG
#define EBADMSG EIO
#endif
#ifndef EREMOTEIO
#define EREMOTEIO EIO
#endif
#ifdef _WIN32
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0600
#endif
#include <windows.h>
#else
#include <fcntl.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
#endif

struct avic_serial_rtu {
#ifdef _WIN32
    HANDLE handle;
#else
    int fd;
#endif
    int timeout_ms;
    int baud;
    int rts; /* 0=none, 1=RTS_UP, 2=RTS_DOWN */
};

static int valid_baud_rate(int baud) {
    switch (baud) {
        case 1200: case 2400: case 4800: case 9600:
        case 19200: case 38400: case 57600: case 115200:
            return 1;
        default:
            return 0;
    }
}

static uint16_t crc16(const uint8_t *data, size_t length) {
    uint16_t crc = 0xFFFFu;
    for (size_t i = 0; i < length; ++i) {
        crc ^= data[i];
        for (unsigned bit = 0; bit < 8; ++bit)
            crc = (uint16_t)((crc >> 1) ^ ((crc & 1u) ? 0xA001u : 0u));
    }
    return crc;
}

#ifndef _WIN32
static speed_t baud_constant(int baud) {
    switch (baud) {
        case 1200: return B1200;
        case 2400: return B2400;
        case 4800: return B4800;
        case 9600: return B9600;
        case 19200: return B19200;
        case 38400: return B38400;
        case 57600: return B57600;
        case 115200: return B115200;
        default: return (speed_t)0;
    }
}

static int64_t monotonic_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return -1;
    return (int64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static int wait_fd(int fd, short events, int64_t deadline) {
    for (;;) {
        int64_t now = monotonic_ms();
        if (now < 0) return -1;
        int64_t remaining = deadline - now;
        if (remaining <= 0) { errno = ETIMEDOUT; return -1; }
        struct pollfd descriptor = { fd, events, 0 };
        int rc = poll(&descriptor, 1, remaining > INT_MAX ? INT_MAX : (int)remaining);
        if (rc > 0) {
            if (descriptor.revents & (POLLERR | POLLHUP | POLLNVAL)) {
                errno = EIO;
                return -1;
            }
            if (descriptor.revents & events) return 0;
        } else if (rc == 0) {
            errno = ETIMEDOUT;
            return -1;
        } else if (errno != EINTR) return -1;
    }
}
#endif

static int serial_write_all(avic_serial_rtu *serial, const uint8_t *data, size_t length) {
#ifdef _WIN32
    size_t done = 0;
    COMMTIMEOUTS timeouts;
    if (!GetCommTimeouts(serial->handle, &timeouts)) { errno = EIO; return -1; }
    timeouts.WriteTotalTimeoutMultiplier = 0;
    timeouts.WriteTotalTimeoutConstant = (DWORD)serial->timeout_ms;
    if (!SetCommTimeouts(serial->handle, &timeouts)) { errno = EIO; return -1; }
    while (done < length) {
        DWORD written = 0;
        DWORD amount = (DWORD)(length - done);
        if (!WriteFile(serial->handle, data + done, amount, &written, NULL) || written == 0) {
            errno = EIO;
            return -1;
        }
        done += written;
    }
    return 0;
#else
    size_t done = 0;
    int64_t deadline = monotonic_ms() + serial->timeout_ms;
    while (done < length) {
        if (wait_fd(serial->fd, POLLOUT, deadline) != 0) return -1;
        ssize_t written = write(serial->fd, data + done, length - done);
        if (written > 0) done += (size_t)written;
        else if (written < 0 && errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) return -1;
    }
    return 0;
#endif
}

static int serial_read_exact(avic_serial_rtu *serial, uint8_t *data, size_t length) {
#ifdef _WIN32
    size_t done = 0;
    ULONGLONG deadline = GetTickCount64() + (ULONGLONG)serial->timeout_ms;
    while (done < length) {
        ULONGLONG now = GetTickCount64();
        if (now >= deadline) { errno = ETIMEDOUT; return -1; }
        COMMTIMEOUTS timeouts;
        memset(&timeouts, 0, sizeof(timeouts));
        timeouts.ReadTotalTimeoutConstant = (DWORD)(deadline - now);
        if (!SetCommTimeouts(serial->handle, &timeouts)) { errno = EIO; return -1; }
        DWORD received = 0;
        DWORD amount = (DWORD)(length - done);
        if (!ReadFile(serial->handle, data + done, amount, &received, NULL) || received == 0) {
            errno = ETIMEDOUT;
            return -1;
        }
        done += received;
    }
    return 0;
#else
    size_t done = 0;
    int64_t deadline = monotonic_ms() + serial->timeout_ms;
    while (done < length) {
        if (wait_fd(serial->fd, POLLIN, deadline) != 0) return -1;
        ssize_t received = read(serial->fd, data + done, length - done);
        if (received > 0) done += (size_t)received;
        else if (received < 0 && errno != EINTR && errno != EAGAIN && errno != EWOULDBLOCK) return -1;
    }
    return 0;
#endif
}

static void serial_delay_ms(unsigned int milliseconds) {
#ifdef _WIN32
    Sleep(milliseconds);
#else
    struct timespec delay = {
        (time_t)(milliseconds / 1000u),
        (long)(milliseconds % 1000u) * 1000000L
    };
    struct timespec remaining;
    while (nanosleep(&delay, &remaining) != 0 && errno == EINTR) {
        delay = remaining;
    }
#endif
}

static unsigned int serial_character_delay_ms(const avic_serial_rtu *serial) {
    unsigned int delay = (11000u + (unsigned int)serial->baud - 1u)
        / (unsigned int)serial->baud;
    return delay ? delay : 1u;
}

static void serial_inter_frame_delay(const avic_serial_rtu *serial) {
    unsigned int delay = serial->baud > 19200
        ? 2u
        : (38500u + (unsigned int)serial->baud - 1u)
            / (unsigned int)serial->baud;
    serial_delay_ms(delay ? delay : 1u);
}

static int serial_drain(avic_serial_rtu *serial) {
#ifdef _WIN32
    ULONGLONG deadline = GetTickCount64() + (ULONGLONG)serial->timeout_ms;
    for (;;) {
        COMSTAT status;
        DWORD errors = 0;
        if (!ClearCommError(serial->handle, &errors, &status)) { errno = EIO; return -1; }
        if (status.cbOutQue == 0) {
            serial_delay_ms(serial_character_delay_ms(serial));
            return 0;
        }
        if (GetTickCount64() >= deadline) { errno = ETIMEDOUT; return -1; }
        Sleep(1);
    }
#else
    int64_t deadline = monotonic_ms() + serial->timeout_ms;
    for (;;) {
        int queued = 0;
        if (ioctl(serial->fd, TIOCOUTQ, &queued) != 0) return -1;
        if (queued == 0) {
            serial_delay_ms(serial_character_delay_ms(serial));
            return 0;
        }
        if (monotonic_ms() >= deadline) { errno = ETIMEDOUT; return -1; }
        struct timespec delay = { 0, 1000000L };
        nanosleep(&delay, NULL);
    }
#endif
}

static int set_rts(avic_serial_rtu *serial, int asserted) {
    if (serial->rts == 0) return 0;
#ifdef _WIN32
    if (!EscapeCommFunction(serial->handle, asserted ? SETRTS : CLRRTS)) {
        errno = EIO;
        return -1;
    }
    Sleep(1);
    return 0;
#else
    int flags = 0;
    if (ioctl(serial->fd, TIOCMGET, &flags) != 0) return -1;
    if (asserted) flags |= TIOCM_RTS;
    else flags &= ~TIOCM_RTS;
    if (ioctl(serial->fd, TIOCMSET, &flags) != 0) return -1;
    struct timespec delay = { 0, 1000000L };
    nanosleep(&delay, NULL);
    return 0;
#endif
}

int avic_serial_rtu_open_inherited(
    avic_serial_rtu **out, int baud, char parity, int data_bits,
    int stop_bits, int timeout_ms, const char *rts_mode) {
    if (!out || *out || !valid_baud_rate(baud)
        || timeout_ms < 100 || timeout_ms > 10000
        || (parity != 'N' && parity != 'E' && parity != 'O')
        || data_bits < 5 || data_bits > 8 || (stop_bits != 1 && stop_bits != 2)
        || !rts_mode || (strcmp(rts_mode, "none") && strcmp(rts_mode, "up") && strcmp(rts_mode, "down"))) {
        errno = EINVAL;
        return -1;
    }
    avic_serial_rtu *serial = (avic_serial_rtu *)calloc(1, sizeof(*serial));
    if (!serial) return -1;
    serial->timeout_ms = timeout_ms;
    serial->baud = baud;
    serial->rts = strcmp(rts_mode, "up") == 0 ? 1 : (strcmp(rts_mode, "down") == 0 ? 2 : 0);
#ifdef _WIN32
    char value[64];
    DWORD length = GetEnvironmentVariableA("AVIC_WORKER_SERIAL_HANDLE", value, sizeof(value));
    if (length == 0 || length >= sizeof(value)) { free(serial); errno = EBADF; return -1; }
    char *end = NULL;
    unsigned long long raw = strtoull(value, &end, 10);
    if (!end || *end != '\0' || raw == 0) { free(serial); errno = EBADF; return -1; }
    serial->handle = (HANDLE)(uintptr_t)raw;
    DWORD flags = 0;
    if (!GetHandleInformation(serial->handle, &flags) || GetFileType(serial->handle) != FILE_TYPE_CHAR) {
        free(serial); errno = EBADF; return -1;
    }
    DCB dcb;
    memset(&dcb, 0, sizeof(dcb));
    dcb.DCBlength = sizeof(dcb);
    if (!GetCommState(serial->handle, &dcb)) { free(serial); errno = EIO; return -1; }
    dcb.BaudRate = (DWORD)baud;
    dcb.ByteSize = (BYTE)data_bits;
    dcb.Parity = parity == 'N' ? NOPARITY : (parity == 'E' ? EVENPARITY : ODDPARITY);
    dcb.fParity = parity != 'N';
    dcb.StopBits = stop_bits == 1 ? ONESTOPBIT : TWOSTOPBITS;
    dcb.fBinary = TRUE;
    dcb.fOutX = FALSE;
    dcb.fInX = FALSE;
    dcb.fOutxCtsFlow = FALSE;
    dcb.fOutxDsrFlow = FALSE;
    dcb.fDsrSensitivity = FALSE;
    dcb.fRtsControl = RTS_CONTROL_DISABLE;
    dcb.fAbortOnError = FALSE;
    if (!SetCommState(serial->handle, &dcb)) { free(serial); errno = EIO; return -1; }
    COMMTIMEOUTS timeouts;
    memset(&timeouts, 0, sizeof(timeouts));
    timeouts.ReadIntervalTimeout = 0;
    timeouts.ReadTotalTimeoutConstant = (DWORD)timeout_ms;
    timeouts.WriteTotalTimeoutConstant = (DWORD)timeout_ms;
    if (!SetCommTimeouts(serial->handle, &timeouts)
        || !PurgeComm(serial->handle, PURGE_RXCLEAR | PURGE_TXCLEAR)) {
        free(serial); errno = EIO; return -1;
    }
#else
    const char *value = getenv("AVIC_WORKER_SERIAL_FD");
    if (!value || !*value) { free(serial); errno = EBADF; return -1; }
    char *end = NULL;
    long raw = strtol(value, &end, 10);
    if (!end || *end != '\0' || raw < 3 || raw > INT_MAX) { free(serial); errno = EBADF; return -1; }
    serial->fd = (int)raw;
    struct stat metadata;
    if (fcntl(serial->fd, F_GETFD) < 0 || fstat(serial->fd, &metadata) != 0
        || !S_ISCHR(metadata.st_mode) || !isatty(serial->fd)) {
        free(serial); errno = EBADF; return -1;
    }
    speed_t speed = baud_constant(baud);
    if (speed == (speed_t)0) { free(serial); errno = EINVAL; return -1; }
    struct termios settings;
    if (tcgetattr(serial->fd, &settings) != 0) { free(serial); return -1; }
    settings.c_iflag &= (tcflag_t)~(IGNBRK | BRKINT | PARMRK | ISTRIP | INLCR | IGNCR | ICRNL | IXON | IXOFF | IXANY);
    settings.c_oflag &= (tcflag_t)~OPOST;
    settings.c_lflag &= (tcflag_t)~(ECHO | ECHONL | ICANON | ISIG | IEXTEN);
    settings.c_cflag &= (tcflag_t)~(CSIZE | PARENB | PARODD | CSTOPB);
    settings.c_cflag |= CLOCAL | CREAD;
#ifdef CRTSCTS
    settings.c_cflag &= (tcflag_t)~CRTSCTS;
#endif
    settings.c_cflag |= data_bits == 5 ? CS5 : data_bits == 6 ? CS6 : data_bits == 7 ? CS7 : CS8;
    if (parity != 'N') {
        settings.c_cflag |= PARENB;
        if (parity == 'O') settings.c_cflag |= PARODD;
    }
    if (stop_bits == 2) settings.c_cflag |= CSTOPB;
    settings.c_cc[VMIN] = 0;
    settings.c_cc[VTIME] = 0;
    if (cfsetispeed(&settings, speed) != 0 || cfsetospeed(&settings, speed) != 0
        || tcsetattr(serial->fd, TCSANOW, &settings) != 0 || tcflush(serial->fd, TCIOFLUSH) != 0) {
        free(serial); return -1;
    }
#endif
    *out = serial;
    return 0;
}

int avic_serial_rtu_read(
    avic_serial_rtu *serial, uint8_t unit_id, uint8_t function,
    uint16_t address, uint16_t count, uint8_t *bits, uint16_t *registers) {
    if (!serial || unit_id == 0 || unit_id > 247 || function < 1 || function > 4
        || count == 0 || (function <= 2 && (count > 2000 || !bits))
        || (function >= 3 && (count > 125 || !registers))
        || (uint32_t)address + count > 65536u) {
        errno = EINVAL;
        return -1;
    }
    uint8_t request[8] = {
        unit_id, function, (uint8_t)(address >> 8), (uint8_t)address,
        (uint8_t)(count >> 8), (uint8_t)count, 0, 0
    };
    uint16_t request_crc = crc16(request, 6);
    request[6] = (uint8_t)request_crc;
    request[7] = (uint8_t)(request_crc >> 8);

    /* Enforce t3.5 silence before every request, including the first request
     * and retries after timeout, CRC, or framing errors. */
    serial_inter_frame_delay(serial);
#ifdef _WIN32
    if (!PurgeComm(serial->handle, PURGE_RXCLEAR)) { errno = EIO; return -1; }
#else
    if (tcflush(serial->fd, TCIFLUSH) != 0) return -1;
#endif
    if (serial->rts != 0 && set_rts(serial, serial->rts == 1) != 0) return -1;
    if (serial_write_all(serial, request, sizeof(request)) != 0) return -1;
    if (serial_drain(serial) != 0) return -1;
    if (serial->rts != 0 && set_rts(serial, serial->rts == 2) != 0) return -1;

    uint8_t header[3];
    if (serial_read_exact(serial, header, sizeof(header)) != 0) return -1;
    if (header[0] != unit_id) { errno = EPROTO; return -1; }
    if (header[1] == (uint8_t)(function | 0x80u)) {
        uint8_t exception[5] = { header[0], header[1], header[2], 0, 0 };
        if (serial_read_exact(serial, exception + 3, 2) != 0) return -1;
        uint16_t exception_crc = crc16(exception, 3);
        uint16_t received_exception_crc = (uint16_t)exception[3]
            | (uint16_t)((uint16_t)exception[4] << 8);
        if (exception_crc != received_exception_crc) { errno = EBADMSG; return -1; }
        errno = EREMOTEIO;
        return -1;
    }
    if (header[1] != function) { errno = EPROTO; return -1; }
    size_t expected_bytes = function <= 2 ? ((size_t)count + 7u) / 8u : (size_t)count * 2u;
    if (header[2] != expected_bytes || expected_bytes > 250u) { errno = EPROTO; return -1; }
    uint8_t response[255];
    response[0] = header[0]; response[1] = header[1]; response[2] = header[2];
    if (serial_read_exact(serial, response + 3, expected_bytes + 2u) != 0) return -1;
    size_t response_length = 3u + expected_bytes;
    uint16_t actual_crc = crc16(response, response_length);
    uint16_t received_crc = (uint16_t)response[response_length]
        | (uint16_t)((uint16_t)response[response_length + 1u] << 8);
    if (actual_crc != received_crc) { errno = EBADMSG; return -1; }
    if (function <= 2) {
        for (uint16_t i = 0; i < count; ++i)
            bits[i] = (uint8_t)((response[3u + (i / 8u)] >> (i % 8u)) & 1u);
    } else {
        for (uint16_t i = 0; i < count; ++i)
            registers[i] = (uint16_t)(((uint16_t)response[3u + i * 2u] << 8)
                | response[4u + i * 2u]);
    }
    return (int)count;
}

void avic_serial_rtu_close(avic_serial_rtu **serial) {
    if (!serial || !*serial) return;
#ifdef _WIN32
    /* This is the child-process duplicate; the Supervisor retains its own lease. */
    CloseHandle((*serial)->handle);
#else
    close((*serial)->fd);
#endif
    free(*serial);
    *serial = NULL;
}
