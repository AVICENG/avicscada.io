#define _WIN32_WINNT 0x0601
#define WIN32_LEAN_AND_MEAN
#include "avic_worker_uds_client.h"
#include "avic_worker_data_v1.h"

#include <windows.h>
#include <sddl.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

static int valid_pipe_name(const char *name) {
    static const char prefix[] = "\\\\.\\pipe\\avic-worker-";
    size_t n;
    if (!name) return 0;
    n = strlen(name);
    if (n <= sizeof(prefix) - 1u || n > 240u
        || memcmp(name, prefix, sizeof(prefix) - 1u) != 0) return 0;
    for (size_t i = sizeof(prefix) - 1u; i < n; ++i) {
        unsigned char ch = (unsigned char)name[i];
        if (!((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z')
            || (ch >= '0' && ch <= '9') || ch == '-' || ch == '_' || ch == '.' || ch == ':'))
            return 0;
    }
    return 1;
}

static wchar_t *utf8_to_wide(const char *value) {
    int count;
    wchar_t *wide;
    if (!value) return NULL;
    count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value, -1, NULL, 0);
    if (count <= 0 || count > 512) return NULL;
    wide = (wchar_t *)calloc((size_t)count, sizeof(wchar_t));
    if (!wide) return NULL;
    if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value, -1, wide, count) != count) {
        free(wide);
        return NULL;
    }
    return wide;
}

static int server_token_sid_matches(DWORD pid, const char *expected_sid) {
    HANDLE process = NULL, token = NULL;
    TOKEN_USER *user = NULL;
    DWORD required = 0;
    LPWSTR sid_text = NULL;
    wchar_t *expected = NULL;
    int matches = 0;

    expected = utf8_to_wide(expected_sid);
    if (!expected) goto cleanup;
    process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!process || !OpenProcessToken(process, TOKEN_QUERY, &token)) goto cleanup;
    (void)GetTokenInformation(token, TokenUser, NULL, 0, &required);
    if (required == 0 || required > 65536u) goto cleanup;
    user = (TOKEN_USER *)calloc(1u, required);
    if (!user || !GetTokenInformation(token, TokenUser, user, required, &required))
        goto cleanup;
    if (!ConvertSidToStringSidW(user->User.Sid, &sid_text)) goto cleanup;
    matches = (_wcsicmp(sid_text, expected) == 0);

cleanup:
    if (sid_text) LocalFree(sid_text);
    if (user) free(user);
    if (token) CloseHandle(token);
    if (process) CloseHandle(process);
    if (expected) free(expected);
    return matches;
}

static int overlapped_transfer(HANDLE pipe, void *buffer, DWORD length,
                               DWORD timeout_ms, int writing) {
    OVERLAPPED ov;
    HANDLE event;
    DWORD transferred = 0;
    BOOL ok;
    DWORD error;
    DWORD wait_result;
    memset(&ov, 0, sizeof(ov));
    event = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!event) return -1;
    ov.hEvent = event;
    if (writing)
        ok = WriteFile(pipe, buffer, length, &transferred, &ov);
    else
        ok = ReadFile(pipe, buffer, length, &transferred, &ov);
    if (!ok) {
        error = GetLastError();
        if (error != ERROR_IO_PENDING) {
            CloseHandle(event);
            return -1;
        }
        wait_result = WaitForSingleObject(event, timeout_ms);
        if (wait_result != WAIT_OBJECT_0) {
            (void)CancelIoEx(pipe, &ov);
            (void)WaitForSingleObject(event, INFINITE);
            CloseHandle(event);
            return wait_result == WAIT_TIMEOUT ? 0 : -1;
        }
        if (!GetOverlappedResult(pipe, &ov, &transferred, FALSE)) {
            CloseHandle(event);
            return -1;
        }
    }
    CloseHandle(event);
    return transferred > 0 ? (int)transferred : -1;
}

static int transfer_all(HANDLE pipe, uint8_t *buffer, size_t length,
                        DWORD timeout_ms, int writing) {
    size_t offset = 0;
    while (offset < length) {
        size_t remaining = length - offset;
        DWORD chunk = remaining > 0x7ffff000u ? 0x7ffff000u : (DWORD)remaining;
        int count = overlapped_transfer(pipe, buffer + offset, chunk, timeout_ms, writing);
        if (count <= 0) return count;
        offset += (size_t)count;
    }
    return 1;
}

static avic_worker_uds_status open_trusted_pipe(
    const avic_worker_uds_config *config, HANDLE *pipe_out) {
    wchar_t *name = utf8_to_wide(config->socket_path);
    HANDLE pipe;
    DWORD server_pid = 0;
    if (!name) return AVIC_WORKER_UDS_INVALID_ARGUMENT;
    if (!WaitNamedPipeW(name, config->connect_timeout_ms)) {
        DWORD error = GetLastError();
        free(name);
        return error == ERROR_SEM_TIMEOUT ? AVIC_WORKER_UDS_CONNECT_TIMEOUT
                                          : AVIC_WORKER_UDS_CONNECT_ERROR;
    }
    pipe = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
                       FILE_FLAG_OVERLAPPED, NULL);
    free(name);
    if (pipe == INVALID_HANDLE_VALUE) return AVIC_WORKER_UDS_CONNECT_ERROR;
    if (!GetNamedPipeServerProcessId(pipe, &server_pid)
        || server_pid != config->expected_server_pid
        || !server_token_sid_matches(server_pid, config->expected_server_sid)) {
        CloseHandle(pipe);
        return AVIC_WORKER_UDS_PEER_IDENTITY_MISMATCH;
    }
    *pipe_out = pipe;
    return AVIC_WORKER_UDS_OK;
}

avic_worker_uds_status avic_worker_uds_send_telemetry(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    uint16_t *nack_code) {
    avic_worker_frame_view request;
    avic_worker_frame_view reply;
    uint8_t response[AVIC_WORKER_HEADER_SIZE + 2u];
    uint32_t payload_length;
    HANDLE pipe = INVALID_HANDLE_VALUE;
    avic_worker_uds_status status;
    int io;
    size_t response_length;

    if (nack_code) *nack_code = 0;
    if (!config || !config->socket_path || !frame || !nack_code
        || !valid_pipe_name(config->socket_path)
        || config->expected_server_pid == 0 || !config->expected_server_sid
        || config->connect_timeout_ms == 0 || config->connect_timeout_ms > 60000
        || config->io_timeout_ms == 0 || config->io_timeout_ms > 60000)
        return AVIC_WORKER_UDS_INVALID_ARGUMENT;
    if (avic_worker_frame_decode(frame, frame_length, &request) != AVIC_WORKER_FRAME_OK
        || request.message_kind != AVIC_WORKER_TELEMETRY_BATCH)
        return AVIC_WORKER_UDS_INVALID_REQUEST;

    status = open_trusted_pipe(config, &pipe);
    if (status != AVIC_WORKER_UDS_OK) return status;
    io = transfer_all(pipe, (uint8_t *)(uintptr_t)frame, frame_length,
                      config->io_timeout_ms, 1);
    if (io <= 0) {
        CloseHandle(pipe);
        return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR;
    }
    io = transfer_all(pipe, response, AVIC_WORKER_HEADER_SIZE,
                      config->io_timeout_ms, 0);
    if (io <= 0) {
        CloseHandle(pipe);
        return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR;
    }
    payload_length = ((uint32_t)response[16] << 24)
                   | ((uint32_t)response[17] << 16)
                   | ((uint32_t)response[18] << 8) | (uint32_t)response[19];
    if (payload_length > 2u) {
        CloseHandle(pipe);
        return AVIC_WORKER_UDS_INVALID_RESPONSE;
    }
    if (payload_length) {
        io = transfer_all(pipe, response + AVIC_WORKER_HEADER_SIZE, payload_length,
                          config->io_timeout_ms, 0);
        if (io <= 0) {
            CloseHandle(pipe);
            return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR;
        }
    }
    CloseHandle(pipe);

    response_length = AVIC_WORKER_HEADER_SIZE + payload_length;
    if (avic_worker_frame_decode(response, response_length, &reply) != AVIC_WORKER_FRAME_OK)
        return AVIC_WORKER_UDS_INVALID_RESPONSE;
    if (reply.message_kind != AVIC_WORKER_ACK && reply.message_kind != AVIC_WORKER_NACK)
        return AVIC_WORKER_UDS_INVALID_RESPONSE;
    if (strcmp(reply.worker_id, request.worker_id) != 0
        || reply.station_generation != request.station_generation
        || reply.sequence != request.sequence
        || reply.correlation_id != request.correlation_id)
        return AVIC_WORKER_UDS_RESPONSE_MISMATCH;
    if (reply.message_kind == AVIC_WORKER_ACK)
        return payload_length == 0 ? AVIC_WORKER_UDS_OK : AVIC_WORKER_UDS_INVALID_RESPONSE;
    if (payload_length != 2u) return AVIC_WORKER_UDS_INVALID_RESPONSE;
    *nack_code = (uint16_t)(((uint16_t)reply.payload[0] << 8) | reply.payload[1]);
    return AVIC_WORKER_UDS_NACK;
}



avic_worker_uds_status avic_worker_uds_exchange_bacnet_server(
    const avic_worker_uds_config *config,
    const uint8_t *request_frame,
    size_t request_length,
    uint8_t *response_frame,
    size_t response_capacity,
    size_t *response_length) {
    avic_worker_frame_view request, response;
    uint32_t payload_length;
    HANDLE pipe = INVALID_HANDLE_VALUE;
    int io;
    if (response_length) *response_length = 0;
    if (!config || !config->socket_path || !request_frame || !response_frame
        || !response_length || response_capacity < AVIC_WORKER_HEADER_SIZE
        || !valid_pipe_name(config->socket_path) || config->expected_server_pid == 0
        || !config->expected_server_sid || config->connect_timeout_ms == 0
        || config->connect_timeout_ms > 60000 || config->io_timeout_ms == 0
        || config->io_timeout_ms > 60000
        || avic_worker_frame_decode(request_frame, request_length, &request) != AVIC_WORKER_FRAME_OK
        || (request.message_kind != AVIC_WORKER_BACNET_SERVER_REQUEST
            && request.message_kind != AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST))
        return AVIC_WORKER_UDS_INVALID_ARGUMENT;
    uint16_t expected_response_kind =
        request.message_kind == AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST
            ? AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE
            : AVIC_WORKER_BACNET_SERVER_RESPONSE;
    avic_worker_uds_status status = open_trusted_pipe(config, &pipe);
    if (status != AVIC_WORKER_UDS_OK) return status;
    io = transfer_all(pipe, (uint8_t *)(uintptr_t)request_frame, request_length,
                      config->io_timeout_ms, 1);
    if (io <= 0) { CloseHandle(pipe); return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR; }
    io = transfer_all(pipe, response_frame, AVIC_WORKER_HEADER_SIZE,
                      config->io_timeout_ms, 0);
    if (io <= 0) { CloseHandle(pipe); return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR; }
    payload_length = ((uint32_t)response_frame[16] << 24)
                   | ((uint32_t)response_frame[17] << 16)
                   | ((uint32_t)response_frame[18] << 8) | (uint32_t)response_frame[19];
    if (payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES
        || (size_t)AVIC_WORKER_HEADER_SIZE + payload_length > response_capacity) {
        CloseHandle(pipe); return AVIC_WORKER_UDS_INVALID_RESPONSE;
    }
    if (payload_length) {
        io = transfer_all(pipe, response_frame + AVIC_WORKER_HEADER_SIZE,
                          payload_length, config->io_timeout_ms, 0);
        if (io <= 0) { CloseHandle(pipe); return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR; }
    }
    CloseHandle(pipe);
    size_t length = AVIC_WORKER_HEADER_SIZE + (size_t)payload_length;
    if (avic_worker_frame_decode(response_frame, length, &response) != AVIC_WORKER_FRAME_OK
        || response.message_kind != expected_response_kind
        || strcmp(response.worker_id, request.worker_id) != 0
        || response.station_generation != request.station_generation
        || response.sequence != request.sequence
        || response.correlation_id != request.correlation_id)
        return AVIC_WORKER_UDS_RESPONSE_MISMATCH;
    *response_length = length;
    return AVIC_WORKER_UDS_OK;
}

static avic_worker_uds_status transport_send_adapter(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    uint16_t *nack_code,
    void *context) {
    (void)context;
    return avic_worker_uds_send_telemetry(config, frame, frame_length, nack_code);
}

avic_worker_uds_status avic_worker_uds_send_telemetry_with_retry(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    const avic_worker_retry_policy *policy,
    uint16_t *nack_code) {
    return avic_worker_send_telemetry_with_retry(
        transport_send_adapter, NULL, config, frame, frame_length, policy, nack_code);
}

const char *avic_worker_uds_status_string(avic_worker_uds_status status) {
    static const char *const names[] = {
        "ok", "nack", "invalid_argument", "untrusted_socket_path", "socket_error",
        "connect_timeout", "connect_error", "peer_identity_mismatch", "io_timeout",
        "io_error", "invalid_request", "invalid_response", "response_mismatch"
    };
    size_t index = (size_t)status;
    return index < sizeof(names) / sizeof(names[0]) ? names[index] : "unknown_status";
}
