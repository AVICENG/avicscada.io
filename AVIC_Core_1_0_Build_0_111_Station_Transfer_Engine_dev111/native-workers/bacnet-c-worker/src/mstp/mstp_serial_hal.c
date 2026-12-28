#include "mstp_serial_hal.h"

#include <limits.h>
#include <inttypes.h>
#include <errno.h>
#include <stdlib.h>
#include <stdio.h>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
static HANDLE serial_handle(intptr_t value) { return (HANDLE)value; }

static DWORD baud_constant(uint32_t baud)
{
    switch (baud) {
    case 9600u: return CBR_9600;
    case 19200u: return CBR_19200;
    case 38400u: return CBR_38400;
    case 57600u: return CBR_57600;
    case 76800u: return 76800u;
    case 115200u: return CBR_115200;
    default: return 0u;
    }
}
#else
#include <termios.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <poll.h>
#if defined(__linux__)
#include <linux/serial.h>
#endif
static int serial_fd(intptr_t value)
{
    if (value < 0 || value > INT_MAX) return -1;
    return (int)value;
}
static speed_t baud_constant(uint32_t baud)
{
    switch (baud) {
    case 9600u: return B9600;
    case 19200u: return B19200;
    case 38400u: return B38400;
    case 57600u: return B57600;
    case 115200u: return B115200;
#ifdef B76800
    case 76800u: return B76800;
#endif
    default: return (speed_t)0;
    }
}
#endif

static int valid_handle(intptr_t value)
{
#ifdef _WIN32
    return value != 0 && value != (intptr_t)(-1) &&
           GetFileType(serial_handle(value)) == FILE_TYPE_CHAR;
#else
    return serial_fd(value) >= 0 && isatty(serial_fd(value)) == 1;
#endif
}


avic_mstp_serial_status avic_mstp_serial_parse_inherited_handle(
    const char *text, intptr_t *native_handle)
{
    uintmax_t parsed = 0u;
    const char *cursor;
    char *end = NULL;

    if (native_handle != NULL) *native_handle = (intptr_t)-1;
    if (text == NULL || native_handle == NULL || text[0] == '\0')
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    for (cursor = text; *cursor != '\0'; ++cursor) {
        if (*cursor < '0' || *cursor > '9')
            return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    }
    errno = 0;
    parsed = strtoumax(text, &end, 10);
    if (errno == ERANGE || end == text || end == NULL || *end != '\0' ||
        parsed == 0u || parsed > (uintmax_t)INTPTR_MAX)
        return AVIC_MSTP_SERIAL_INVALID_HANDLE;
    *native_handle = (intptr_t)parsed;
    if (!valid_handle(*native_handle)) {
        *native_handle = (intptr_t)-1;
        return AVIC_MSTP_SERIAL_INVALID_HANDLE;
    }
    return AVIC_MSTP_SERIAL_OK;
}

avic_mstp_serial_status avic_mstp_serial_parse_inherited_handle_at(
    size_t port_index, intptr_t *native_handle)
{
    char variable[64];
    const char *value;
    int written;
    if (native_handle != NULL) *native_handle = (intptr_t)-1;
    if (native_handle == NULL || port_index >= AVIC_MSTP_SERIAL_MAX_PORTS)
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
#ifdef _WIN32
    written = snprintf(variable, sizeof(variable),
        "AVIC_WORKER_SERIAL_HANDLE_%zu", port_index);
#else
    written = snprintf(variable, sizeof(variable),
        "AVIC_WORKER_SERIAL_FD_%zu", port_index);
#endif
    if (written < 0 || (size_t)written >= sizeof(variable))
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    value = getenv(variable);
    if ((value == NULL || value[0] == '\0') && port_index == 0u) {
#ifdef _WIN32
        value = getenv("AVIC_WORKER_SERIAL_HANDLE");
#else
        value = getenv("AVIC_WORKER_SERIAL_FD");
#endif
    }
    if (value == NULL || value[0] == '\0')
        return AVIC_MSTP_SERIAL_INVALID_HANDLE;
    return avic_mstp_serial_parse_inherited_handle(value, native_handle);
}

avic_mstp_serial_status avic_mstp_serial_configure_inherited(
    intptr_t native_handle, const avic_mstp_config *config)
{
    if (config == NULL) return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    if (avic_mstp_config_validate(config) != AVIC_MSTP_CONFIG_OK)
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    if (!valid_handle(native_handle)) return AVIC_MSTP_SERIAL_INVALID_HANDLE;
#ifdef _WIN32
    {
        DCB dcb;
        COMMTIMEOUTS timeouts;
        DWORD baud = baud_constant(config->baud_rate);
        HANDLE handle = serial_handle(native_handle);
        /* Windows serial drivers expose automatic half-duplex direction
         * through RTS_CONTROL_TOGGLE. It asserts RTS for transmitted bytes
         * and releases it after the transmit queue drains. Active-low wiring
         * cannot be represented portably by the Win32 DCB contract, so keep
         * that profile fail-closed instead of silently reversing polarity. */
        if (config->direction_control == AVIC_MSTP_DIRECTION_RTS_ACTIVE_LOW ||
            config->direction_control == AVIC_MSTP_DIRECTION_KERNEL_RS485)
            return AVIC_MSTP_SERIAL_UNSUPPORTED_RS485;
        if (baud == 0u || !GetCommState(handle, &dcb))
            return AVIC_MSTP_SERIAL_CONFIG_FAILED;
        dcb.DCBlength = sizeof(dcb);
        dcb.BaudRate = baud;
        dcb.ByteSize = 8;
        dcb.Parity = NOPARITY;
        dcb.StopBits = ONESTOPBIT;
        dcb.fBinary = TRUE;
        dcb.fParity = FALSE;
        dcb.fOutxCtsFlow = FALSE;
        dcb.fOutxDsrFlow = FALSE;
        dcb.fDtrControl = DTR_CONTROL_DISABLE;
        dcb.fDsrSensitivity = FALSE;
        dcb.fRtsControl = config->direction_control ==
            AVIC_MSTP_DIRECTION_RTS_ACTIVE_HIGH
            ? RTS_CONTROL_TOGGLE : RTS_CONTROL_DISABLE;
        dcb.fTXContinueOnXoff = TRUE;
        dcb.fOutX = FALSE;
        dcb.fInX = FALSE;
        if (!SetCommState(handle, &dcb)) return AVIC_MSTP_SERIAL_CONFIG_FAILED;
        timeouts.ReadIntervalTimeout = MAXDWORD;
        timeouts.ReadTotalTimeoutMultiplier = 0;
        timeouts.ReadTotalTimeoutConstant = 0;
        timeouts.WriteTotalTimeoutMultiplier = 0;
        timeouts.WriteTotalTimeoutConstant = 1000;
        if (!SetCommTimeouts(handle, &timeouts)) return AVIC_MSTP_SERIAL_CONFIG_FAILED;
    }
#else
    {
        struct termios options;
        speed_t speed = baud_constant(config->baud_rate);
        int fd = serial_fd(native_handle);
        if (speed == (speed_t)0 || tcgetattr(fd, &options) != 0)
            return AVIC_MSTP_SERIAL_CONFIG_FAILED;
        options.c_iflag &= (tcflag_t)~(IGNBRK | BRKINT | PARMRK | ISTRIP | INLCR | IGNCR | ICRNL | IXON);
        options.c_oflag &= (tcflag_t)~OPOST;
        options.c_lflag &= (tcflag_t)~(ECHO | ECHONL | ICANON | ISIG | IEXTEN);
        options.c_cflag &= (tcflag_t)~(CSIZE | PARENB | CSTOPB);
#ifdef CRTSCTS
        options.c_cflag &= (tcflag_t)~CRTSCTS;
#endif
        options.c_cflag |= (tcflag_t)(CS8 | CLOCAL | CREAD);
        options.c_iflag &= (tcflag_t)~(IXON | IXOFF | IXANY);
        options.c_cc[VMIN] = 0;
        options.c_cc[VTIME] = 0;
        if (cfsetispeed(&options, speed) != 0 ||
            cfsetospeed(&options, speed) != 0 ||
            tcsetattr(fd, TCSANOW, &options) != 0)
            return AVIC_MSTP_SERIAL_CONFIG_FAILED;
#if defined(__linux__)
        if (config->direction_control == AVIC_MSTP_DIRECTION_KERNEL_RS485 ||
            config->direction_control == AVIC_MSTP_DIRECTION_RTS_ACTIVE_HIGH ||
            config->direction_control == AVIC_MSTP_DIRECTION_RTS_ACTIVE_LOW) {
            struct serial_rs485 rs485;
            if (ioctl(fd, TIOCGRS485, &rs485) != 0)
                return AVIC_MSTP_SERIAL_UNSUPPORTED_RS485;
            rs485.flags = SER_RS485_ENABLED;
            if (config->direction_control == AVIC_MSTP_DIRECTION_RTS_ACTIVE_HIGH)
                rs485.flags |= SER_RS485_RTS_ON_SEND;
            else
                rs485.flags &= ~SER_RS485_RTS_ON_SEND;
            rs485.flags &= ~SER_RS485_RTS_AFTER_SEND;
            if (ioctl(fd, TIOCSRS485, &rs485) != 0)
                return AVIC_MSTP_SERIAL_UNSUPPORTED_RS485;
        }
#else
        if (config->direction_control != AVIC_MSTP_DIRECTION_NONE)
            return AVIC_MSTP_SERIAL_UNSUPPORTED_RS485;
#endif
    }
#endif
    return AVIC_MSTP_SERIAL_OK;
}

avic_mstp_serial_status avic_mstp_serial_read(
    intptr_t native_handle, uint8_t *buffer, size_t capacity, size_t *bytes_read)
{
    if (bytes_read != NULL) *bytes_read = 0u;
    if (buffer == NULL || bytes_read == NULL || capacity == 0u)
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    if (!valid_handle(native_handle)) return AVIC_MSTP_SERIAL_INVALID_HANDLE;
#ifdef _WIN32
    {
        DWORD count = 0;
        DWORD request = capacity > MAXDWORD ? MAXDWORD : (DWORD)capacity;
        if (!ReadFile(serial_handle(native_handle), buffer, request, &count, NULL))
            return AVIC_MSTP_SERIAL_IO_FAILED;
        *bytes_read = (size_t)count;
    }
#else
    {
        struct pollfd descriptor;
        int ready;
        ssize_t count;
        descriptor.fd = serial_fd(native_handle);
        descriptor.events = POLLIN;
        descriptor.revents = 0;
        do { ready = poll(&descriptor, 1u, 0); }
        while (ready < 0 && errno == EINTR);
        if (ready == 0) return AVIC_MSTP_SERIAL_OK;
        if (ready < 0 ||
            (descriptor.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0)
            return AVIC_MSTP_SERIAL_IO_FAILED;
        if ((descriptor.revents & POLLIN) == 0) return AVIC_MSTP_SERIAL_OK;
        do { count = read(serial_fd(native_handle), buffer, capacity); }
        while (count < 0 && errno == EINTR);
        if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))
            return AVIC_MSTP_SERIAL_OK;
        if (count < 0) return AVIC_MSTP_SERIAL_IO_FAILED;
        *bytes_read = (size_t)count;
    }
#endif
    return AVIC_MSTP_SERIAL_OK;
}

avic_mstp_serial_status avic_mstp_serial_write(
    intptr_t native_handle, const uint8_t *buffer, size_t length, size_t *bytes_written)
{
    if (bytes_written != NULL) *bytes_written = 0u;
    if ((buffer == NULL && length != 0u) || bytes_written == NULL)
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    if (!valid_handle(native_handle)) return AVIC_MSTP_SERIAL_INVALID_HANDLE;
#ifdef _WIN32
    {
        DWORD count = 0;
        DWORD request = length > MAXDWORD ? MAXDWORD : (DWORD)length;
        if (!WriteFile(serial_handle(native_handle), buffer, request, &count, NULL))
            return AVIC_MSTP_SERIAL_IO_FAILED;
        *bytes_written = (size_t)count;
    }
#else
    {
        ssize_t count;
        do { count = write(serial_fd(native_handle), buffer, length); }
        while (count < 0 && errno == EINTR);
        if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return AVIC_MSTP_SERIAL_OK;
        if (count < 0) return AVIC_MSTP_SERIAL_IO_FAILED;
        *bytes_written = (size_t)count;
    }
#endif
    return AVIC_MSTP_SERIAL_OK;
}


avic_mstp_serial_status avic_mstp_serial_write_all(
    intptr_t native_handle, const uint8_t *buffer, size_t length)
{
    size_t offset = 0u;
    unsigned attempts = 0u;
#ifndef _WIN32
    int waited_for_writable = 0;
#endif
    if (buffer == NULL || length == 0u ||
        length > AVIC_MSTP_SERIAL_MAX_TRANSFER)
        return AVIC_MSTP_SERIAL_INVALID_ARGUMENT;
    while (offset < length) {
        size_t written = 0u;
        avic_mstp_serial_status status;
        if (++attempts > 64u) return AVIC_MSTP_SERIAL_IO_FAILED;
        status = avic_mstp_serial_write(native_handle, buffer + offset,
                                        length - offset, &written);
        if (status != AVIC_MSTP_SERIAL_OK) return status;
        if (written > length - offset)
            return AVIC_MSTP_SERIAL_IO_FAILED;
        if (written == 0u) {
#ifdef _WIN32
            /* A synchronous Windows serial write that reports zero progress
             * has timed out; do not spin or replay an uncertain partial frame. */
            return AVIC_MSTP_SERIAL_IO_FAILED;
#else
            {
                struct pollfd descriptor;
                int ready;
                if (waited_for_writable != 0)
                    return AVIC_MSTP_SERIAL_IO_FAILED;
                waited_for_writable = 1;
                descriptor.fd = serial_fd(native_handle);
                descriptor.events = POLLOUT;
                descriptor.revents = 0;
                do { ready = poll(&descriptor, 1u, 1000); }
                while (ready < 0 && errno == EINTR);
                if (ready <= 0 || (descriptor.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0)
                    return AVIC_MSTP_SERIAL_IO_FAILED;
                if ((descriptor.revents & POLLOUT) == 0)
                    return AVIC_MSTP_SERIAL_IO_FAILED;
            }
#endif
            continue;
        }
        offset += written;
    }
    return avic_mstp_serial_drain(native_handle);
}

avic_mstp_serial_status avic_mstp_serial_drain(intptr_t native_handle)
{
    if (!valid_handle(native_handle)) return AVIC_MSTP_SERIAL_INVALID_HANDLE;
#ifdef _WIN32
    return FlushFileBuffers(serial_handle(native_handle))
        ? AVIC_MSTP_SERIAL_OK : AVIC_MSTP_SERIAL_IO_FAILED;
#else
    return tcdrain(serial_fd(native_handle)) == 0
        ? AVIC_MSTP_SERIAL_OK : AVIC_MSTP_SERIAL_IO_FAILED;
#endif
}

const char *avic_mstp_serial_status_string(avic_mstp_serial_status status)
{
    switch (status) {
    case AVIC_MSTP_SERIAL_OK: return "ok";
    case AVIC_MSTP_SERIAL_INVALID_ARGUMENT: return "invalid-argument";
    case AVIC_MSTP_SERIAL_INVALID_HANDLE: return "invalid-inherited-handle";
    case AVIC_MSTP_SERIAL_CONFIG_FAILED: return "serial-config-failed";
    case AVIC_MSTP_SERIAL_IO_FAILED: return "serial-io-failed";
    case AVIC_MSTP_SERIAL_UNSUPPORTED_RS485: return "rs485-direction-unsupported";
    default: return "unknown";
    }
}
