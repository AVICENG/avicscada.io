#define _GNU_SOURCE
#include "avic_worker_uds_client.h"
#include "avic_worker_data_v1.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#ifndef SO_PEERCRED
#error "AVIC Worker UDS client requires Linux SO_PEERCRED"
#endif

static int64_t monotonic_ms(void) {
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) return -1;
    return (int64_t)now.tv_sec * 1000 + (int64_t)(now.tv_nsec / 1000000);
}

static int wait_ready(int fd, short events, int64_t deadline_ms) {
    for (;;) {
        int64_t now = monotonic_ms();
        if (now < 0) return -1;
        int64_t remaining = deadline_ms - now;
        if (remaining <= 0) return 0;
        int timeout = remaining > 2147483647 ? 2147483647 : (int)remaining;
        struct pollfd item = { fd, events, 0 };
        int result = poll(&item, 1, timeout);
        if (result == 0) return 0;
        if (result < 0) {
            if (errno == EINTR) continue;
            return -1;
        }
        if (item.revents & events) return 1;
        if (item.revents & (POLLERR | POLLHUP | POLLNVAL)) return -1;
    }
}

static int send_all(int fd, const uint8_t *data, size_t length, int64_t deadline_ms) {
    size_t offset = 0;
    while (offset < length) {
        int ready = wait_ready(fd, POLLOUT, deadline_ms);
        if (ready <= 0) return ready;
        ssize_t sent = send(fd, data + offset, length - offset, MSG_NOSIGNAL);
        if (sent > 0) offset += (size_t)sent;
        else if (sent < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        else return -1;
    }
    return 1;
}

static int receive_all(int fd, uint8_t *data, size_t length, int64_t deadline_ms) {
    size_t offset = 0;
    while (offset < length) {
        int ready = wait_ready(fd, POLLIN, deadline_ms);
        if (ready <= 0) return ready;
        ssize_t received = recv(fd, data + offset, length - offset, 0);
        if (received > 0) offset += (size_t)received;
        else if (received < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        else return -1;
    }
    return 1;
}

static int trusted_socket_path(const avic_worker_uds_config *config) {
    struct stat info;
    if (lstat(config->socket_path, &info) != 0) return 0;
    if (!S_ISSOCK(info.st_mode) || info.st_uid != config->expected_server_uid)
        return 0;
    if ((info.st_mode & 0077) != 0) return 0;
    return 1;
}

static avic_worker_uds_status connect_endpoint(
    const avic_worker_uds_config *config, int *socket_out) {
    struct sockaddr_un address;
    size_t path_length = strlen(config->socket_path);
    if (path_length == 0 || path_length >= sizeof(address.sun_path) || path_length > 100)
        return AVIC_WORKER_UDS_INVALID_ARGUMENT;
    if (!trusted_socket_path(config)) return AVIC_WORKER_UDS_UNTRUSTED_SOCKET_PATH;

    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return AVIC_WORKER_UDS_SOCKET_ERROR;
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) < 0) {
        close(fd);
        return AVIC_WORKER_UDS_SOCKET_ERROR;
    }
    int fd_flags = fcntl(fd, F_GETFD, 0);
    if (fd_flags < 0 || fcntl(fd, F_SETFD, fd_flags | FD_CLOEXEC) < 0) {
        close(fd);
        return AVIC_WORKER_UDS_SOCKET_ERROR;
    }

    memset(&address, 0, sizeof(address));
    address.sun_family = AF_UNIX;
    memcpy(address.sun_path, config->socket_path, path_length + 1u);
    int result = connect(fd, (struct sockaddr *)&address, sizeof(address));
    if (result != 0 && errno != EINPROGRESS) {
        close(fd);
        return AVIC_WORKER_UDS_CONNECT_ERROR;
    }
    if (result != 0) {
        int64_t now = monotonic_ms();
        if (now < 0) { close(fd); return AVIC_WORKER_UDS_SOCKET_ERROR; }
        int ready = wait_ready(fd, POLLOUT, now + config->connect_timeout_ms);
        if (ready == 0) { close(fd); return AVIC_WORKER_UDS_CONNECT_TIMEOUT; }
        if (ready < 0) { close(fd); return AVIC_WORKER_UDS_CONNECT_ERROR; }
        int socket_error = 0;
        socklen_t error_length = sizeof(socket_error);
        if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &socket_error, &error_length) != 0
            || socket_error != 0) {
            close(fd);
            return AVIC_WORKER_UDS_CONNECT_ERROR;
        }
    }

    struct ucred peer;
    socklen_t peer_length = sizeof(peer);
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &peer, &peer_length) != 0
        || peer.pid != config->expected_server_pid
        || peer.uid != config->expected_server_uid
        || peer.gid != config->expected_server_gid) {
        close(fd);
        return AVIC_WORKER_UDS_PEER_IDENTITY_MISMATCH;
    }
    *socket_out = fd;
    return AVIC_WORKER_UDS_OK;
}

avic_worker_uds_status avic_worker_uds_send_telemetry(
    const avic_worker_uds_config *config,
    const uint8_t *frame,
    size_t frame_length,
    uint16_t *nack_code) {
    if (nack_code) *nack_code = 0;
    if (!config || !config->socket_path || !frame || !nack_code
        || config->expected_server_pid <= 0
        || config->connect_timeout_ms == 0 || config->connect_timeout_ms > 60000
        || config->io_timeout_ms == 0 || config->io_timeout_ms > 60000)
        return AVIC_WORKER_UDS_INVALID_ARGUMENT;

    avic_worker_frame_view request;
    if (avic_worker_frame_decode(frame, frame_length, &request) != AVIC_WORKER_FRAME_OK
        || request.message_kind != AVIC_WORKER_TELEMETRY_BATCH)
        return AVIC_WORKER_UDS_INVALID_REQUEST;

    int fd = -1;
    avic_worker_uds_status status = connect_endpoint(config, &fd);
    if (status != AVIC_WORKER_UDS_OK) return status;

    int64_t now = monotonic_ms();
    if (now < 0) { close(fd); return AVIC_WORKER_UDS_SOCKET_ERROR; }
    int64_t deadline = now + config->io_timeout_ms;
    int io = send_all(fd, frame, frame_length, deadline);
    if (io <= 0) {
        close(fd);
        return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR;
    }

    uint8_t response[AVIC_WORKER_HEADER_SIZE + 2u];
    io = receive_all(fd, response, AVIC_WORKER_HEADER_SIZE, deadline);
    if (io <= 0) {
        close(fd);
        return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR;
    }
    uint32_t payload_length = ((uint32_t)response[16] << 24)
                            | ((uint32_t)response[17] << 16)
                            | ((uint32_t)response[18] << 8)
                            | (uint32_t)response[19];
    if (payload_length > 2u) {
        close(fd);
        return AVIC_WORKER_UDS_INVALID_RESPONSE;
    }
    if (payload_length) {
        io = receive_all(fd, response + AVIC_WORKER_HEADER_SIZE, payload_length, deadline);
        if (io <= 0) {
            close(fd);
            return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR;
        }
    }
    close(fd);

    avic_worker_frame_view reply;
    size_t response_length = AVIC_WORKER_HEADER_SIZE + payload_length;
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
    avic_worker_frame_view request;
    if (response_length) *response_length = 0;
    if (!config || !request_frame || !response_frame || !response_length
        || response_capacity < AVIC_WORKER_HEADER_SIZE
        || config->expected_server_pid <= 0
        || config->connect_timeout_ms == 0 || config->connect_timeout_ms > 60000
        || config->io_timeout_ms == 0 || config->io_timeout_ms > 60000
        || avic_worker_frame_decode(request_frame, request_length, &request) != AVIC_WORKER_FRAME_OK
        || (request.message_kind != AVIC_WORKER_BACNET_SERVER_REQUEST
            && request.message_kind != AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST))
        return AVIC_WORKER_UDS_INVALID_ARGUMENT;
    uint16_t expected_response_kind =
        request.message_kind == AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST
            ? AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE
            : AVIC_WORKER_BACNET_SERVER_RESPONSE;
    int fd = -1;
    avic_worker_uds_status status = connect_endpoint(config, &fd);
    if (status != AVIC_WORKER_UDS_OK) return status;
    int64_t now = monotonic_ms();
    if (now < 0) { close(fd); return AVIC_WORKER_UDS_SOCKET_ERROR; }
    int64_t deadline = now + config->io_timeout_ms;
    int io = send_all(fd, request_frame, request_length, deadline);
    if (io <= 0) { close(fd); return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR; }
    io = receive_all(fd, response_frame, AVIC_WORKER_HEADER_SIZE, deadline);
    if (io <= 0) { close(fd); return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR; }
    uint32_t payload_length = ((uint32_t)response_frame[16] << 24)
                            | ((uint32_t)response_frame[17] << 16)
                            | ((uint32_t)response_frame[18] << 8)
                            | (uint32_t)response_frame[19];
    if (payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES
        || (size_t)AVIC_WORKER_HEADER_SIZE + payload_length > response_capacity) {
        close(fd); return AVIC_WORKER_UDS_INVALID_RESPONSE;
    }
    if (payload_length) {
        io = receive_all(fd, response_frame + AVIC_WORKER_HEADER_SIZE, payload_length, deadline);
        if (io <= 0) { close(fd); return io == 0 ? AVIC_WORKER_UDS_IO_TIMEOUT : AVIC_WORKER_UDS_IO_ERROR; }
    }
    close(fd);
    size_t length = AVIC_WORKER_HEADER_SIZE + (size_t)payload_length;
    avic_worker_frame_view response;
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
