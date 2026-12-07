#define _WIN32_WINNT 0x0601
#define WIN32_LEAN_AND_MEAN
#include "avic_avaq_transport_v1.h"

#include <windows.h>
#include <sddl.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

struct avic_avaq_client { HANDLE pipe; uint32_t io_timeout_ms; };

static wchar_t *to_wide(const char *value) {
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value, -1, NULL, 0);
    if (n <= 0 || n > 512) return NULL;
    wchar_t *wide = calloc((size_t)n, sizeof(wchar_t));
    if (!wide) return NULL;
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value, -1, wide, n) != n) {
        free(wide); return NULL;
    }
    return wide;
}
static int server_sid_matches(DWORD pid, const char *expected_sid) {
    HANDLE process = NULL, token = NULL;
    TOKEN_USER *user = NULL;
    DWORD required = 0;
    LPWSTR actual = NULL;
    wchar_t *expected = to_wide(expected_sid);
    int matches = 0;
    if (!expected) return 0;
    process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!process || !OpenProcessToken(process, TOKEN_QUERY, &token)) goto done;
    (void)GetTokenInformation(token, TokenUser, NULL, 0, &required);
    if (!required || required > 65536u) goto done;
    user = calloc(1, required);
    if (!user || !GetTokenInformation(token, TokenUser, user, required, &required)) goto done;
    if (!ConvertSidToStringSidW(user->User.Sid, &actual)) goto done;
    matches = _wcsicmp(actual, expected) == 0;
done:
    if (actual) LocalFree(actual);
    free(user); free(expected);
    if (token) CloseHandle(token);
    if (process) CloseHandle(process);
    return matches;
}
static int server_start_token_matches(DWORD pid, uint64_t expected) {
    HANDLE process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!process) return 0;
    FILETIME creation, exit_time, kernel, user;
    int matches = 0;
    if (GetProcessTimes(process, &creation, &exit_time, &kernel, &user)) {
        uint64_t actual = ((uint64_t)creation.dwHighDateTime << 32)
                        | (uint64_t)creation.dwLowDateTime;
        matches = actual != 0 && actual == expected;
    }
    CloseHandle(process);
    return matches;
}
static int transfer(HANDLE pipe, uint8_t *buffer, size_t length, uint32_t timeout, int writing) {
    size_t offset = 0;
    ULONGLONG start = GetTickCount64();
    ULONGLONG deadline = start + (ULONGLONG)timeout;
    while (offset < length) {
        ULONGLONG now = GetTickCount64();
        if (now >= deadline) return 0;
        DWORD remaining = (DWORD)(deadline - now);
        DWORD chunk = (DWORD)((length - offset) > 0x7ffff000u ? 0x7ffff000u : length - offset);
        OVERLAPPED ov; memset(&ov, 0, sizeof(ov));
        ov.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL);
        if (!ov.hEvent) return -1;
        DWORD done = 0;
        BOOL ok = writing ? WriteFile(pipe, buffer + offset, chunk, &done, &ov)
                          : ReadFile(pipe, buffer + offset, chunk, &done, &ov);
        if (!ok && GetLastError() == ERROR_IO_PENDING) {
            DWORD wait = WaitForSingleObject(ov.hEvent, remaining);
            if (wait != WAIT_OBJECT_0) {
                (void)CancelIoEx(pipe, &ov);
                (void)WaitForSingleObject(ov.hEvent, INFINITE);
                CloseHandle(ov.hEvent);
                return wait == WAIT_TIMEOUT ? 0 : -1;
            }
            if (!GetOverlappedResult(pipe, &ov, &done, FALSE)) {
                CloseHandle(ov.hEvent); return -1;
            }
        } else if (!ok) {
            CloseHandle(ov.hEvent); return -1;
        }
        CloseHandle(ov.hEvent);
        if (!done) return -1;
        offset += done;
    }
    return 1;
}
avic_avaq_status avic_avaq_client_connect(
    const avic_avaq_client_config *cfg, avic_avaq_client **out) {
    if (out) *out = NULL;
    if (!cfg || !out || !cfg->endpoint || !cfg->expected_server_pid || !cfg->expected_server_start_token || !cfg->expected_server_sid
        || !cfg->connect_timeout_ms || cfg->connect_timeout_ms > 60000
        || !cfg->io_timeout_ms || cfg->io_timeout_ms > 60000)
        return AVIC_AVAQ_INVALID_ARGUMENT;
    static const char prefix[] = "\\\\.\\pipe\\avic-avaq-";
    size_t n = strlen(cfg->endpoint);
    if (n <= sizeof(prefix)-1 || n > 240 || memcmp(cfg->endpoint, prefix, sizeof(prefix)-1))
        return AVIC_AVAQ_INVALID_ARGUMENT;
    wchar_t *name = to_wide(cfg->endpoint);
    if (!name) return AVIC_AVAQ_INVALID_ARGUMENT;
    DWORD start = GetTickCount();
    HANDLE pipe = INVALID_HANDLE_VALUE;
    for (;;) {
        pipe = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
                           FILE_FLAG_OVERLAPPED, NULL);
        if (pipe != INVALID_HANDLE_VALUE) break;
        DWORD error = GetLastError();
        if (error != ERROR_PIPE_BUSY && error != ERROR_FILE_NOT_FOUND) {
            free(name); return AVIC_AVAQ_IO_ERROR;
        }
        DWORD elapsed = GetTickCount() - start;
        if (elapsed >= cfg->connect_timeout_ms) { free(name); return AVIC_AVAQ_IO_TIMEOUT; }
        DWORD remain = cfg->connect_timeout_ms - elapsed;
        (void)WaitNamedPipeW(name, remain);
    }
    free(name);
    DWORD server_pid = 0;
    if (!GetNamedPipeServerProcessId(pipe, &server_pid)
        || server_pid != cfg->expected_server_pid
        || !server_start_token_matches(server_pid, cfg->expected_server_start_token)
        || !server_sid_matches(server_pid, cfg->expected_server_sid)) {
        CloseHandle(pipe); return AVIC_AVAQ_IO_ERROR;
    }
    avic_avaq_client *client = calloc(1, sizeof(*client));
    if (!client) { CloseHandle(pipe); return AVIC_AVAQ_IO_ERROR; }
    client->pipe = pipe; client->io_timeout_ms = cfg->io_timeout_ms;
    *out = client;
    return AVIC_AVAQ_OK;
}
avic_avaq_status avic_avaq_client_send(
    avic_avaq_client *client, const uint8_t *frame, size_t length) {
    avic_avaq_frame_view view;
    if (!client || !frame) return AVIC_AVAQ_INVALID_ARGUMENT;
    avic_avaq_status s = avic_avaq_decode(frame, length, &view);
    if (s != AVIC_AVAQ_OK) return s;
    int rc = transfer(client->pipe, (uint8_t *)frame, length, client->io_timeout_ms, 1);
    return rc == 1 ? AVIC_AVAQ_OK : (rc == 0 ? AVIC_AVAQ_IO_TIMEOUT : AVIC_AVAQ_IO_ERROR);
}
avic_avaq_status avic_avaq_client_receive(
    avic_avaq_client *client, uint8_t *buffer, size_t cap, avic_avaq_frame_view *view) {
    if (!client || !buffer || !view) return AVIC_AVAQ_INVALID_ARGUMENT;
    if (cap < AVIC_AVAQ_HEADER_SIZE) return AVIC_AVAQ_BUFFER_TOO_SMALL;
    int rc = transfer(client->pipe, buffer, AVIC_AVAQ_HEADER_SIZE, client->io_timeout_ms, 0);
    if (rc != 1) return rc == 0 ? AVIC_AVAQ_IO_TIMEOUT : AVIC_AVAQ_IO_ERROR;
    if (buffer[0] != 0x41 || buffer[1] != 0x56 || buffer[2] != 0x41 || buffer[3] != 0x51)
        return AVIC_AVAQ_BAD_MAGIC;
    uint32_t payload = ((uint32_t)buffer[16] << 24) | ((uint32_t)buffer[17] << 16)
                     | ((uint32_t)buffer[18] << 8) | buffer[19];
    if (payload > AVIC_AVAQ_MAX_PAYLOAD) return AVIC_AVAQ_PAYLOAD_TOO_LARGE;
    if (cap < AVIC_AVAQ_HEADER_SIZE + (size_t)payload) return AVIC_AVAQ_BUFFER_TOO_SMALL;
    if (payload) {
        rc = transfer(client->pipe, buffer + AVIC_AVAQ_HEADER_SIZE, payload, client->io_timeout_ms, 0);
        if (rc != 1) return rc == 0 ? AVIC_AVAQ_IO_TIMEOUT : AVIC_AVAQ_IO_ERROR;
    }
    return avic_avaq_decode(buffer, AVIC_AVAQ_HEADER_SIZE + payload, view);
}
void avic_avaq_client_close(avic_avaq_client *client) {
    if (!client) return;
    if (client->pipe != INVALID_HANDLE_VALUE) CloseHandle(client->pipe);
    free(client);
}
