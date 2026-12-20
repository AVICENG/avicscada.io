#define WIN32_LEAN_AND_MEAN
#include "mstp_uart_hal.h"

#include <windows.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

struct mstp_uart { HANDLE handle; };

static mstp_uart_status_t win_error_status(DWORD error)
{
    switch (error) {
    case ERROR_OPERATION_ABORTED:
    case ERROR_GEN_FAILURE:
    case ERROR_DEVICE_NOT_CONNECTED:
    case ERROR_BAD_COMMAND:
        return MSTP_UART_DISCONNECTED;
    default:
        return MSTP_UART_IO_ERROR;
    }
}

static int parse_handle(const char *value, uintptr_t *out)
{
    char *end = NULL;
    unsigned long long parsed;
    if (!value || !*value || !out) return 0;
    {
        const char *cursor;
        for (cursor = value; *cursor != '\0'; ++cursor) {
            if (*cursor < '0' || *cursor > '9') return 0;
        }
    }
    parsed = strtoull(value, &end, 10);
    if (!end || *end != '\0' || parsed == 0ULL ||
        parsed > (unsigned long long)UINTPTR_MAX) return 0;
    *out = (uintptr_t)parsed;
    return 1;
}

mstp_uart_status_t mstp_uart_attach_inherited(mstp_uart_t **out_uart)
{
    const char *value = getenv("AVIC_WORKER_SERIAL_HANDLE");
    uintptr_t raw = 0u;
    HANDLE handle;
    DCB dcb;
    mstp_uart_t *uart;
    if (!out_uart) return MSTP_UART_INVALID_ARGUMENT;
    *out_uart = NULL;
    if (!parse_handle(value, &raw)) return MSTP_UART_INVALID_HANDLE;
    handle = (HANDLE)raw;
    if (handle == NULL || handle == INVALID_HANDLE_VALUE ||
        GetFileType(handle) != FILE_TYPE_CHAR) return MSTP_UART_INVALID_HANDLE;
    ZeroMemory(&dcb, sizeof(dcb));
    dcb.DCBlength = sizeof(dcb);
    if (!GetCommState(handle, &dcb)) return MSTP_UART_INVALID_HANDLE;
    uart = (mstp_uart_t *)calloc(1u, sizeof(*uart));
    if (!uart) return MSTP_UART_NO_MEMORY;
    uart->handle = handle;
    *out_uart = uart;
    return MSTP_UART_OK;
}

mstp_uart_status_t mstp_uart_configure(
    mstp_uart_t *uart, uint32_t baud_rate, uint8_t data_bits,
    uint8_t stop_bits, char parity)
{
    DCB dcb;
    COMMTIMEOUTS timeouts;
    if (!uart || !uart->handle || uart->handle == INVALID_HANDLE_VALUE)
        return MSTP_UART_INVALID_HANDLE;
    if (baud_rate < 1u || data_bits != 8u || stop_bits != 1u || parity != 'N')
        return MSTP_UART_CONFIG_ERROR;
    ZeroMemory(&dcb, sizeof(dcb));
    dcb.DCBlength = sizeof(dcb);
    if (!GetCommState(uart->handle, &dcb)) return win_error_status(GetLastError());
    dcb.BaudRate = baud_rate;
    dcb.ByteSize = 8;
    dcb.Parity = NOPARITY;
    dcb.StopBits = ONESTOPBIT;
    dcb.fBinary = TRUE;
    dcb.fParity = FALSE;
    dcb.fOutxCtsFlow = FALSE;
    dcb.fOutxDsrFlow = FALSE;
    dcb.fDtrControl = DTR_CONTROL_DISABLE;
    dcb.fDsrSensitivity = FALSE;
    dcb.fOutX = FALSE;
    dcb.fInX = FALSE;
    dcb.fRtsControl = RTS_CONTROL_DISABLE;
    dcb.fAbortOnError = FALSE;
    if (!SetCommState(uart->handle, &dcb)) return win_error_status(GetLastError());

    ZeroMemory(&timeouts, sizeof(timeouts));
    timeouts.ReadIntervalTimeout = MAXDWORD;
    timeouts.ReadTotalTimeoutMultiplier = 0;
    timeouts.ReadTotalTimeoutConstant = 1;
    timeouts.WriteTotalTimeoutMultiplier = 0;
    timeouts.WriteTotalTimeoutConstant = 1;
    if (!SetCommTimeouts(uart->handle, &timeouts))
        return win_error_status(GetLastError());
    return MSTP_UART_OK;
}

static mstp_uart_status_t set_read_timeout(HANDLE handle, DWORD remaining)
{
    COMMTIMEOUTS timeouts;
    if (remaining == 0u) remaining = 1u;
    ZeroMemory(&timeouts, sizeof(timeouts));
    timeouts.ReadIntervalTimeout = MAXDWORD;
    timeouts.ReadTotalTimeoutMultiplier = 0;
    timeouts.ReadTotalTimeoutConstant = remaining;
    timeouts.WriteTotalTimeoutMultiplier = 0;
    timeouts.WriteTotalTimeoutConstant = remaining;
    if (!SetCommTimeouts(handle, &timeouts)) return win_error_status(GetLastError());
    return MSTP_UART_OK;
}

static mstp_uart_status_t remaining_timeout(ULONGLONG deadline, DWORD *remaining)
{
    ULONGLONG now = GetTickCount64();
    ULONGLONG left;
    if (now >= deadline) { *remaining = 0u; return MSTP_UART_TIMEOUT; }
    left = deadline - now;
    *remaining = left > (ULONGLONG)MAXDWORD ? MAXDWORD : (DWORD)left;
    return MSTP_UART_OK;
}

mstp_uart_status_t mstp_uart_read_exact_timeout(
    mstp_uart_t *uart, uint8_t *buffer, size_t length,
    uint32_t timeout_ms, size_t *bytes_read)
{
    ULONGLONG deadline;
    size_t offset = 0u;
    if (bytes_read) *bytes_read = 0u;
    if (!uart || !uart->handle || uart->handle == INVALID_HANDLE_VALUE)
        return MSTP_UART_INVALID_HANDLE;
    if ((!buffer && length != 0u) || !bytes_read) return MSTP_UART_INVALID_ARGUMENT;
    if (length == 0u) return MSTP_UART_OK;
    deadline = GetTickCount64() + (ULONGLONG)timeout_ms;
    while (offset < length) {
        DWORD remaining = 0u, count = 0u;
        mstp_uart_status_t status = remaining_timeout(deadline, &remaining);
        if (status != MSTP_UART_OK) { *bytes_read = offset; return status; }
        status = set_read_timeout(uart->handle, remaining);
        if (status != MSTP_UART_OK) { *bytes_read = offset; return status; }
        if (!ReadFile(uart->handle, buffer + offset,
                      (DWORD)((length - offset) > MAXDWORD ? MAXDWORD : length - offset),
                      &count, NULL)) {
            *bytes_read = offset;
            return win_error_status(GetLastError());
        }
        if (count == 0u) { *bytes_read = offset; return MSTP_UART_TIMEOUT; }
        offset += (size_t)count;
    }
    *bytes_read = offset;
    return MSTP_UART_OK;
}

mstp_uart_status_t mstp_uart_write_all(
    mstp_uart_t *uart, const uint8_t *buffer, size_t length,
    uint32_t timeout_ms, size_t *bytes_written)
{
    ULONGLONG deadline;
    size_t offset = 0u;
    if (bytes_written) *bytes_written = 0u;
    if (!bytes_written) return MSTP_UART_INVALID_ARGUMENT;
    if (!uart || !uart->handle || uart->handle == INVALID_HANDLE_VALUE)
        return MSTP_UART_INVALID_HANDLE;
    if (!buffer && length != 0u) return MSTP_UART_INVALID_ARGUMENT;
    if (length == 0u) return MSTP_UART_OK;
    deadline = GetTickCount64() + (ULONGLONG)timeout_ms;
    while (offset < length) {
        DWORD remaining = 0u, count = 0u;
        COMMTIMEOUTS timeouts;
        mstp_uart_status_t status = remaining_timeout(deadline, &remaining);
        if (status != MSTP_UART_OK) {
            *bytes_written = offset;
            return status;
        }
        ZeroMemory(&timeouts, sizeof(timeouts));
        timeouts.ReadIntervalTimeout = MAXDWORD;
        timeouts.ReadTotalTimeoutMultiplier = 0;
        timeouts.ReadTotalTimeoutConstant = remaining ? remaining : 1u;
        timeouts.WriteTotalTimeoutMultiplier = 0;
        timeouts.WriteTotalTimeoutConstant = remaining ? remaining : 1u;
        if (!SetCommTimeouts(uart->handle, &timeouts)) {
            *bytes_written = offset;
            return win_error_status(GetLastError());
        }
        if (!WriteFile(uart->handle, buffer + offset,
                       (DWORD)((length - offset) > MAXDWORD ? MAXDWORD : length - offset),
                       &count, NULL)) {
            *bytes_written = offset;
            return win_error_status(GetLastError());
        }
        if (count == 0u) {
            *bytes_written = offset;
            return MSTP_UART_TIMEOUT;
        }
        offset += (size_t)count;
        *bytes_written = offset;
    }
    return MSTP_UART_OK;
}

mstp_uart_status_t mstp_uart_drain_tx(mstp_uart_t *uart, uint32_t timeout_ms)
{
    ULONGLONG deadline;
    if (!uart || !uart->handle || uart->handle == INVALID_HANDLE_VALUE)
        return MSTP_UART_INVALID_HANDLE;
    deadline = GetTickCount64() + (ULONGLONG)timeout_ms;
    for (;;) {
        DWORD errors = 0u;
        COMSTAT state;
        ULONGLONG now;
        if (!ClearCommError(uart->handle, &errors, &state))
            return win_error_status(GetLastError());
        if (state.cbOutQue == 0u) return MSTP_UART_OK;
        now = GetTickCount64();
        if (now >= deadline) return MSTP_UART_TIMEOUT;
        Sleep((DWORD)((deadline - now) > 2u ? 2u : deadline - now));
    }
}

void mstp_uart_close(mstp_uart_t *uart)
{
    if (!uart) return;
    if (uart->handle && uart->handle != INVALID_HANDLE_VALUE)
        (void)CloseHandle(uart->handle);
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
