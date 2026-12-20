#define _POSIX_C_SOURCE 200809L
#include "mstp_uart_hal.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef _WIN32
#include <windows.h>
static int test_rejects_non_serial_handle(void)
{
    char path[MAX_PATH];
    HANDLE file;
    char value[2 * sizeof(uintptr_t) + 2];
    mstp_uart_t *uart = NULL;
    DWORD length = GetTempPathA(MAX_PATH, path);
    if (length == 0u || length >= MAX_PATH) return 1;
    {
        const char *suffix = "avic-mstp-hal-invalid-handle.tmp";
        size_t path_length = strlen(path);
        size_t suffix_length = strlen(suffix);
        if (path_length + suffix_length >= sizeof(path)) return 2;
        memcpy(path + path_length, suffix, suffix_length + 1u);
    }
    file = CreateFileA(path, GENERIC_READ | GENERIC_WRITE, 0, NULL, CREATE_ALWAYS,
                       FILE_ATTRIBUTE_TEMPORARY, NULL);
    if (file == INVALID_HANDLE_VALUE) return 3;
    (void)snprintf(value, sizeof(value), "%llu",
                      (unsigned long long)(uintptr_t)file);
    if (_putenv_s("AVIC_WORKER_SERIAL_HANDLE", value) != 0) {
        CloseHandle(file); DeleteFileA(path); return 4;
    }
    if (mstp_uart_attach_inherited(&uart) != MSTP_UART_INVALID_HANDLE || uart != NULL) {
        CloseHandle(file); DeleteFileA(path); return 5;
    }
    CloseHandle(file);
    DeleteFileA(path);
    (void)_putenv_s("AVIC_WORKER_SERIAL_HANDLE", "");
    return 0;
}
#else
#include <unistd.h>
static int test_rejects_non_tty_descriptor(void)
{
    int pipe_fds[2];
    int saved = -1;
    char value[16];
    mstp_uart_t *uart = NULL;
    if (pipe(pipe_fds) != 0) return 1;
    saved = dup(198);
    if (dup2(pipe_fds[0], 198) < 0) {
        close(pipe_fds[0]); close(pipe_fds[1]); return 2;
    }
    (void)close(pipe_fds[0]);
    (void)snprintf(value, sizeof(value), "%d", 198);
    if (setenv("AVIC_WORKER_SERIAL_FD", value, 1) != 0) {
        close(198); close(pipe_fds[1]); if (saved >= 0) { dup2(saved, 198); close(saved); }
        return 3;
    }
    if (mstp_uart_attach_inherited(&uart) != MSTP_UART_INVALID_HANDLE || uart != NULL) {
        close(198); close(pipe_fds[1]); if (saved >= 0) { dup2(saved, 198); close(saved); }
        return 4;
    }
    close(198);
    close(pipe_fds[1]);
    if (saved >= 0) { (void)dup2(saved, 198); close(saved); }
    (void)unsetenv("AVIC_WORKER_SERIAL_FD");
    return 0;
}
#endif

static int test_write_reports_zero_before_handle_validation(void)
{
    const uint8_t byte = 0x55u;
    size_t written = (size_t)-1;
    mstp_uart_status_t status = mstp_uart_write_all(
        NULL, &byte, 1u, 10u, &written);
    return status == MSTP_UART_INVALID_HANDLE && written == 0u ? 0 : 1;
}

int main(void)
{
#ifdef _WIN32
    int rc = test_rejects_non_serial_handle();
#else
    int rc = test_rejects_non_tty_descriptor();
#endif
    if (rc == 0) rc = test_write_reports_zero_before_handle_validation();
    if (rc != 0) {
        fprintf(stderr, "mstp_uart_hal_tests failed: %d\n", rc);
        return rc;
    }
    puts("mstp_uart_hal_tests passed");
    return 0;
}
