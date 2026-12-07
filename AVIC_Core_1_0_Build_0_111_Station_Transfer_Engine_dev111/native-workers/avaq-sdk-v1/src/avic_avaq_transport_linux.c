#define _GNU_SOURCE
#include "avic_avaq_transport_v1.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#ifndef SO_PEERCRED
#error "AVAQ UDS requires Linux SO_PEERCRED"
#endif

struct avic_avaq_client { int fd; uint32_t io_timeout_ms; };

static int64_t now_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return -1;
    return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}
static int wait_fd(int fd, short events, int64_t deadline) {
    for (;;) {
        int64_t now = now_ms();
        if (now < 0) return -1;
        int64_t left = deadline - now;
        if (left <= 0) return 0;
        struct pollfd pfd = { fd, events, 0 };
        int rc = poll(&pfd, 1, left > 2147483647 ? 2147483647 : (int)left);
        if (rc == 0) return 0;
        if (rc < 0) { if (errno == EINTR) continue; return -1; }
        if (pfd.revents & events) return 1;
        if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) return -1;
    }
}
static int transfer(int fd, void *buffer, size_t length, uint32_t timeout, int write_mode) {
    size_t offset = 0;
    int64_t start = now_ms();
    if (start < 0) return -1;
    int64_t deadline = start + timeout;
    while (offset < length) {
        int ready = wait_fd(fd, write_mode ? POLLOUT : POLLIN, deadline);
        if (ready <= 0) return ready;
        ssize_t n = write_mode
            ? send(fd, (const uint8_t *)buffer + offset, length - offset, MSG_NOSIGNAL)
            : recv(fd, (uint8_t *)buffer + offset, length - offset, 0);
        if (n > 0) offset += (size_t)n;
        else if (n < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        else return -1;
    }
    return 1;
}
static int process_start_token_matches(uint32_t pid, uint64_t expected) {
    char path[64], line[4096], *close, *save = NULL, *token;
    if (!pid || !expected || snprintf(path, sizeof(path), "/proc/%u/stat", pid) <= 0)
        return 0;
    FILE *file = fopen(path, "r");
    if (!file) return 0;
    int ok = fgets(line, sizeof(line), file) != NULL;
    fclose(file);
    if (!ok) return 0;
    close = strrchr(line, ')');
    if (!close) return 0;
    line[strcspn(line, "\\n")] = 0;
    unsigned field = 0;
    token = strtok_r(close + 1, " ", &save);
    while (token) {
        if (field == 19) {
            char *end = NULL;
            unsigned long long actual = strtoull(token, &end, 10);
            return end && *end == 0 && (uint64_t)actual == expected;
        }
        ++field;
        token = strtok_r(NULL, " ", &save);
    }
    return 0;
}
static avic_avaq_status io_status(int rc) {
    return rc == 0 ? AVIC_AVAQ_IO_TIMEOUT : AVIC_AVAQ_IO_ERROR;
}
avic_avaq_status avic_avaq_client_connect(
    const avic_avaq_client_config *cfg, avic_avaq_client **out) {
    struct sockaddr_un addr;
    struct stat st;
    struct ucred peer;
    socklen_t peer_len = sizeof(peer);
    size_t path_len;
    int fd, flags, rc;
    if (out) *out = NULL;
    if (!cfg || !out || !cfg->endpoint || !cfg->expected_server_pid
        || !cfg->connect_timeout_ms || cfg->connect_timeout_ms > 60000
        || !cfg->io_timeout_ms || cfg->io_timeout_ms > 60000)
        return AVIC_AVAQ_INVALID_ARGUMENT;
    path_len = strlen(cfg->endpoint);
    if (!path_len || path_len >= sizeof(addr.sun_path) || path_len > 100)
        return AVIC_AVAQ_INVALID_ARGUMENT;
    if (lstat(cfg->endpoint, &st) != 0 || !S_ISSOCK(st.st_mode)
        || st.st_uid != cfg->expected_server_uid || (st.st_mode & 0077) != 0)
        return AVIC_AVAQ_IO_ERROR;
    fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return AVIC_AVAQ_IO_ERROR;
    flags = fcntl(fd, F_GETFL, 0);
    if (flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) < 0) {
        close(fd); return AVIC_AVAQ_IO_ERROR;
    }
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    memcpy(addr.sun_path, cfg->endpoint, path_len + 1);
    rc = connect(fd, (struct sockaddr *)&addr, sizeof(addr));
    if (rc != 0 && errno != EINPROGRESS) { close(fd); return AVIC_AVAQ_IO_ERROR; }
    if (rc != 0) {
        int64_t start = now_ms();
        if (start < 0) { close(fd); return AVIC_AVAQ_IO_ERROR; }
        rc = wait_fd(fd, POLLOUT, start + cfg->connect_timeout_ms);
        if (rc <= 0) { close(fd); return io_status(rc); }
        int error = 0; socklen_t error_len = sizeof(error);
        if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &error_len) != 0 || error) {
            close(fd); return AVIC_AVAQ_IO_ERROR;
        }
    }
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &peer, &peer_len) != 0
        || (uint32_t)peer.pid != cfg->expected_server_pid
        || (uint32_t)peer.uid != cfg->expected_server_uid
        || (uint32_t)peer.gid != cfg->expected_server_gid\n        || !process_start_token_matches((uint32_t)peer.pid, cfg->expected_server_start_token)) {
        close(fd); return AVIC_AVAQ_IO_ERROR;
    }
    struct avic_avaq_client *client = calloc(1, sizeof(*client));
    if (!client) { close(fd); return AVIC_AVAQ_IO_ERROR; }
    client->fd = fd; client->io_timeout_ms = cfg->io_timeout_ms;
    *out = client;
    return AVIC_AVAQ_OK;
}
avic_avaq_status avic_avaq_client_send(
    avic_avaq_client *client, const uint8_t *frame, size_t length) {
    avic_avaq_frame_view view;
    if (!client || !frame) return AVIC_AVAQ_INVALID_ARGUMENT;
    avic_avaq_status s = avic_avaq_decode(frame, length, &view);
    if (s != AVIC_AVAQ_OK) return s;
    int rc = transfer(client->fd, (void *)frame, length, client->io_timeout_ms, 1);
    return rc == 1 ? AVIC_AVAQ_OK : io_status(rc);
}
avic_avaq_status avic_avaq_client_receive(
    avic_avaq_client *client, uint8_t *buffer, size_t cap, avic_avaq_frame_view *view) {
    uint32_t payload_len;
    if (!client || !buffer || !view) return AVIC_AVAQ_INVALID_ARGUMENT;
    if (cap < AVIC_AVAQ_HEADER_SIZE) return AVIC_AVAQ_BUFFER_TOO_SMALL;
    int rc = transfer(client->fd, buffer, AVIC_AVAQ_HEADER_SIZE, client->io_timeout_ms, 0);
    if (rc != 1) return io_status(rc);
    if (buffer[0] != 0x41 || buffer[1] != 0x56 || buffer[2] != 0x41 || buffer[3] != 0x51)
        return AVIC_AVAQ_BAD_MAGIC;
    payload_len = ((uint32_t)buffer[16] << 24) | ((uint32_t)buffer[17] << 16)
                | ((uint32_t)buffer[18] << 8) | buffer[19];
    if (payload_len > AVIC_AVAQ_MAX_PAYLOAD) return AVIC_AVAQ_PAYLOAD_TOO_LARGE;
    if (cap < AVIC_AVAQ_HEADER_SIZE + (size_t)payload_len) return AVIC_AVAQ_BUFFER_TOO_SMALL;
    if (payload_len) {
        rc = transfer(client->fd, buffer + AVIC_AVAQ_HEADER_SIZE, payload_len, client->io_timeout_ms, 0);
        if (rc != 1) return io_status(rc);
    }
    return avic_avaq_decode(buffer, AVIC_AVAQ_HEADER_SIZE + payload_len, view);
}
void avic_avaq_client_close(avic_avaq_client *client) {
    if (!client) return;
    if (client->fd >= 0) close(client->fd);
    free(client);
}
