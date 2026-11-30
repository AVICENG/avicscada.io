#define _WIN32_WINNT 0x0601
#define WIN32_LEAN_AND_MEAN
#include "avic_worker_uds_client.h"
#include "avic_worker_data_v1.h"

#include <windows.h>
#include <sddl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct pipe_server_context {
    HANDLE pipe;
    uint16_t response_kind;
    uint16_t nack_code;
    int failed;
} pipe_server_context;

static int read_exact(HANDLE pipe, uint8_t *buffer, size_t length) {
    size_t offset = 0;
    while (offset < length) {
        DWORD count = 0;
        DWORD request = (DWORD)((length - offset) > 0x7ffff000u
            ? 0x7ffff000u : (length - offset));
        if (!ReadFile(pipe, buffer + offset, request, &count, NULL) || count == 0)
            return 0;
        offset += count;
    }
    return 1;
}

static int write_exact(HANDLE pipe, const uint8_t *buffer, size_t length) {
    size_t offset = 0;
    while (offset < length) {
        DWORD count = 0;
        DWORD request = (DWORD)((length - offset) > 0x7ffff000u
            ? 0x7ffff000u : (length - offset));
        if (!WriteFile(pipe, buffer + offset, request, &count, NULL) || count == 0)
            return 0;
        offset += count;
    }
    return 1;
}

static DWORD WINAPI pipe_server_thread(LPVOID opaque) {
    pipe_server_context *context = (pipe_server_context *)opaque;
    uint8_t request[AVIC_WORKER_MAX_FRAME_BYTES];
    uint8_t response[AVIC_WORKER_HEADER_SIZE + 2u];
    uint32_t payload_length;
    size_t request_length;
    BOOL connected = ConnectNamedPipe(context->pipe, NULL);
    if (!connected && GetLastError() != ERROR_PIPE_CONNECTED) {
        context->failed = 1;
        CloseHandle(context->pipe);
        return 1;
    }
    if (!read_exact(context->pipe, request, AVIC_WORKER_HEADER_SIZE)) {
        context->failed = 1;
        DisconnectNamedPipe(context->pipe);
        CloseHandle(context->pipe);
        return 1;
    }
    payload_length = ((uint32_t)request[16] << 24)
                   | ((uint32_t)request[17] << 16)
                   | ((uint32_t)request[18] << 8)
                   | (uint32_t)request[19];
    if (payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES
        || !read_exact(context->pipe, request + AVIC_WORKER_HEADER_SIZE, payload_length)) {
        context->failed = 1;
        DisconnectNamedPipe(context->pipe);
        CloseHandle(context->pipe);
        return 1;
    }
    request_length = AVIC_WORKER_HEADER_SIZE + payload_length;
    avic_worker_frame_view decoded;
    if (avic_worker_frame_decode(request, request_length, &decoded) != AVIC_WORKER_FRAME_OK
        || decoded.message_kind != AVIC_WORKER_TELEMETRY_BATCH) {
        context->failed = 1;
        DisconnectNamedPipe(context->pipe);
        CloseHandle(context->pipe);
        return 1;
    }

    memcpy(response, request, AVIC_WORKER_HEADER_SIZE);
    response[10] = (uint8_t)(context->response_kind >> 8);
    response[11] = (uint8_t)context->response_kind;
    if (context->response_kind == AVIC_WORKER_NACK) {
        response[16] = 0;
        response[17] = 0;
        response[18] = 0;
        response[19] = 2;
        response[AVIC_WORKER_HEADER_SIZE] = (uint8_t)(context->nack_code >> 8);
        response[AVIC_WORKER_HEADER_SIZE + 1u] = (uint8_t)context->nack_code;
        if (!write_exact(context->pipe, response, AVIC_WORKER_HEADER_SIZE + 2u))
            context->failed = 1;
    } else {
        response[16] = 0;
        response[17] = 0;
        response[18] = 0;
        response[19] = 0;
        if (!write_exact(context->pipe, response, AVIC_WORKER_HEADER_SIZE))
            context->failed = 1;
    }
    (void)FlushFileBuffers(context->pipe);
    (void)DisconnectNamedPipe(context->pipe);
    CloseHandle(context->pipe);
    return context->failed ? 1u : 0u;
}

static char *current_process_sid_utf8(void) {
    HANDLE token = NULL;
    TOKEN_USER *user = NULL;
    DWORD required = 0;
    LPWSTR sid_wide = NULL;
    char *sid_utf8 = NULL;
    int bytes;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) goto cleanup;
    (void)GetTokenInformation(token, TokenUser, NULL, 0, &required);
    if (required == 0 || required > 65536u) goto cleanup;
    user = (TOKEN_USER *)calloc(1u, required);
    if (!user || !GetTokenInformation(token, TokenUser, user, required, &required))
        goto cleanup;
    if (!ConvertSidToStringSidW(user->User.Sid, &sid_wide)) goto cleanup;
    bytes = WideCharToMultiByte(CP_UTF8, 0, sid_wide, -1, NULL, 0, NULL, NULL);
    if (bytes <= 0) goto cleanup;
    sid_utf8 = (char *)calloc((size_t)bytes, 1u);
    if (!sid_utf8
        || WideCharToMultiByte(CP_UTF8, 0, sid_wide, -1, sid_utf8, bytes, NULL, NULL) != bytes) {
        free(sid_utf8);
        sid_utf8 = NULL;
    }

cleanup:
    if (sid_wide) LocalFree(sid_wide);
    if (user) free(user);
    if (token) CloseHandle(token);
    return sid_utf8;
}

static int run_delivery_reply_test(uint16_t response_kind) {
    wchar_t pipe_name[240];
    char pipe_name_utf8[240];
    char *sid = current_process_sid_utf8();
    HANDLE server_pipe;
    HANDLE thread;
    pipe_server_context context;
    avic_worker_frame_fields fields = {
        AVIC_WORKER_TELEMETRY_BATCH, 0, "bacnet-a", 1, 1, 77
    };
    static const uint8_t payload[] =
        "{\"schema_version\":1,\"items\":[{\"point_id\":\"ahu.temp\","
        "\"value\":22.5,\"quality\":\"GOOD\",\"sequence\":1}]}";
    uint8_t frame[AVIC_WORKER_HEADER_SIZE + sizeof(payload) - 1u];
    size_t frame_length = 0;
    avic_worker_uds_config config;
    uint16_t nack_code = 0;
    avic_worker_uds_status status;
    int result = 1;

    if (!sid) return 1;
    _snwprintf_s(pipe_name, sizeof(pipe_name) / sizeof(pipe_name[0]), _TRUNCATE,
                 L"\\\\.\\pipe\\avic-worker-bacnet-a-%lu-%llu",
                 (unsigned long)GetCurrentProcessId(),
                 (unsigned long long)GetTickCount64());
    if (WideCharToMultiByte(CP_UTF8, 0, pipe_name, -1, pipe_name_utf8,
                            (int)sizeof(pipe_name_utf8), NULL, NULL) <= 0) {
        free(sid);
        return 1;
    }
    server_pipe = CreateNamedPipeW(
        pipe_name,
        PIPE_ACCESS_DUPLEX,
        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
        1, 4096, 4096, 0, NULL);
    if (server_pipe == INVALID_HANDLE_VALUE) {
        free(sid);
        return 1;
    }
    context.pipe = server_pipe;
    context.response_kind = response_kind;
    context.nack_code = 0x1234;
    context.failed = 0;
    thread = CreateThread(NULL, 0, pipe_server_thread, &context, 0, NULL);
    if (!thread) {
        CloseHandle(server_pipe);
        free(sid);
        return 1;
    }

    if (avic_worker_frame_encode(frame, sizeof(frame), &fields, payload,
                                 sizeof(payload) - 1u, &frame_length)
        != AVIC_WORKER_FRAME_OK) {
        (void)WaitForSingleObject(thread, 3000);
        CloseHandle(thread);
        free(sid);
        return 1;
    }
    memset(&config, 0, sizeof(config));
    config.socket_path = pipe_name_utf8;
    config.connect_timeout_ms = 2000;
    config.io_timeout_ms = 2000;
    config.expected_server_pid = GetCurrentProcessId();
    config.expected_server_sid = sid;
    status = avic_worker_uds_send_telemetry(&config, frame, frame_length, &nack_code);

    if (response_kind == AVIC_WORKER_ACK) {
        result = status == AVIC_WORKER_UDS_OK && nack_code == 0 ? 0 : 1;
    } else {
        result = status == AVIC_WORKER_UDS_NACK && nack_code == 0x1234 ? 0 : 1;
    }
    if (WaitForSingleObject(thread, 5000) != WAIT_OBJECT_0) result = 1;
    if (context.failed) result = 1;
    CloseHandle(thread);
    free(sid);
    return result;
}

int main(void) {
    if (run_delivery_reply_test(AVIC_WORKER_ACK) != 0) {
        fprintf(stderr, "Windows Named Pipe ACK client test failed\n");
        return 1;
    }
    if (run_delivery_reply_test(AVIC_WORKER_NACK) != 0) {
        fprintf(stderr, "Windows Named Pipe NACK client test failed\n");
        return 1;
    }
    return 0;
}
