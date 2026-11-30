#define _GNU_SOURCE
#include "avic_worker_uds_client.h"
#include "avic_worker_data_v1.h"

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int failures = 0;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

enum server_mode { SERVER_ACK, SERVER_NACK, SERVER_BAD_CORRELATION, SERVER_DELAY };

static int read_exact(int fd, uint8_t *data, size_t length) {
    size_t offset = 0;
    while (offset < length) {
        ssize_t n = recv(fd, data + offset, length - offset, 0);
        if (n > 0) offset += (size_t)n;
        else if (n < 0 && errno == EINTR) continue;
        else return 0;
    }
    return 1;
}
static int write_exact(int fd, const uint8_t *data, size_t length) {
    size_t offset = 0;
    while (offset < length) {
        ssize_t n = send(fd, data + offset, length - offset, MSG_NOSIGNAL);
        if (n > 0) offset += (size_t)n;
        else if (n < 0 && errno == EINTR) continue;
        else return 0;
    }
    return 1;
}
static void delay_ms(long ms) {
    struct timespec delay = { ms / 1000, (ms % 1000) * 1000000L };
    while (nanosleep(&delay, &delay) != 0 && errno == EINTR) {}
}

static pid_t start_server(const char *path, enum server_mode mode, int *ready_fd) {
    int pipefd[2];
    if (pipe(pipefd) != 0) return -1;
    pid_t pid = fork();
    if (pid < 0) return -1;
    if (pid == 0) {
        close(pipefd[0]);
        int listener = socket(AF_UNIX, SOCK_STREAM, 0);
        if (listener < 0) _exit(10);
        struct sockaddr_un address;
        memset(&address, 0, sizeof(address));
        address.sun_family = AF_UNIX;
        if (strlen(path) >= sizeof(address.sun_path)) _exit(11);
        strcpy(address.sun_path, path);
        if (bind(listener, (struct sockaddr *)&address, sizeof(address)) != 0) _exit(12);
        if (chmod(path, 0600) != 0 || listen(listener, 1) != 0) _exit(13);
        char ready = 'R';
        if (write(pipefd[1], &ready, 1) != 1) _exit(14);
        close(pipefd[1]);

        int client = accept(listener, NULL, NULL);
        if (client < 0) _exit(15);
        uint8_t frame[AVIC_WORKER_HEADER_SIZE + 32];
        if (!read_exact(client, frame, AVIC_WORKER_HEADER_SIZE)) _exit(16);
        uint32_t payload_len = ((uint32_t)frame[16] << 24)
                             | ((uint32_t)frame[17] << 16)
                             | ((uint32_t)frame[18] << 8) | frame[19];
        if (payload_len > 32 || !read_exact(client, frame + AVIC_WORKER_HEADER_SIZE, payload_len))
            _exit(17);
        avic_worker_frame_view request;
        size_t request_length = AVIC_WORKER_HEADER_SIZE + payload_len;
        if (avic_worker_frame_decode(frame, request_length, &request) != AVIC_WORKER_FRAME_OK)
            _exit(18);
        if (mode == SERVER_DELAY) delay_ms(150);

        uint8_t response[AVIC_WORKER_HEADER_SIZE + 2];
        uint8_t nack_payload[2] = { 0, 1 };
        avic_worker_frame_fields fields = {
            mode == SERVER_NACK ? AVIC_WORKER_NACK : AVIC_WORKER_ACK,
            0, request.worker_id, request.station_generation, request.sequence,
            request.correlation_id + (mode == SERVER_BAD_CORRELATION ? 1u : 0u)
        };
        size_t response_length = 0;
        const uint8_t *payload = mode == SERVER_NACK ? nack_payload : NULL;
        size_t response_payload_length = mode == SERVER_NACK ? 2u : 0u;
        if (avic_worker_frame_encode(response, sizeof(response), &fields,
                                     payload, response_payload_length, &response_length)
            != AVIC_WORKER_FRAME_OK) _exit(19);
        if (mode != SERVER_DELAY) (void)write_exact(client, response, response_length);
        close(client);
        close(listener);
        unlink(path);
        _exit(0);
    }
    close(pipefd[1]);
    char ready = 0;
    ssize_t n;
    do { n = read(pipefd[0], &ready, 1); } while (n < 0 && errno == EINTR);
    close(pipefd[0]);
    if (n != 1 || ready != 'R') {
        (void)waitpid(pid, NULL, 0);
        return -1;
    }
    *ready_fd = -1;
    return pid;
}

static avic_worker_uds_status run_case(const char *directory, enum server_mode mode,
                                       pid_t expected_pid, uint32_t io_timeout,
                                       uint16_t *nack_code) {
    char path[sizeof(((struct sockaddr_un *)0)->sun_path)];
    (void)snprintf(path, sizeof(path), "%s/worker.sock", directory);
    int ready_fd = -1;
    pid_t server = start_server(path, mode, &ready_fd);
    if (server < 0) return AVIC_WORKER_UDS_SOCKET_ERROR;

    const uint8_t payload[] = "{\"samples\":[]}";
    avic_worker_frame_fields fields = {
        AVIC_WORKER_TELEMETRY_BATCH, 0, "test-worker", 7, 1, 101
    };
    uint8_t frame[AVIC_WORKER_HEADER_SIZE + sizeof(payload) - 1u];
    size_t frame_length = 0;
    if (avic_worker_frame_encode(frame, sizeof(frame), &fields, payload,
                                 sizeof(payload) - 1u, &frame_length)
        != AVIC_WORKER_FRAME_OK) {
        (void)waitpid(server, NULL, 0);
        return AVIC_WORKER_UDS_INVALID_REQUEST;
    }
    avic_worker_uds_config config = {
        path, 1000, io_timeout, expected_pid > 0 ? expected_pid : server,
        getuid(), getgid()
    };
    avic_worker_uds_status status =
        avic_worker_uds_send_telemetry(&config, frame, frame_length, nack_code);
    (void)waitpid(server, NULL, 0);
    (void)unlink(path);
    return status;
}

static void test_ack_nack_and_response_binding(const char *directory) {
    uint16_t code = 0;
    CHECK(run_case(directory, SERVER_ACK, 0, 1000, &code) == AVIC_WORKER_UDS_OK);
    CHECK(run_case(directory, SERVER_NACK, 0, 1000, &code) == AVIC_WORKER_UDS_NACK);
    CHECK(code == 1);
    CHECK(run_case(directory, SERVER_BAD_CORRELATION, 0, 1000, &code)
          == AVIC_WORKER_UDS_RESPONSE_MISMATCH);
}

static void test_peer_identity_and_deadline(const char *directory) {
    uint16_t code = 0;
    CHECK(run_case(directory, SERVER_ACK, getpid() + 100000, 1000, &code)
          == AVIC_WORKER_UDS_PEER_IDENTITY_MISMATCH);
    CHECK(run_case(directory, SERVER_DELAY, 0, 40, &code) == AVIC_WORKER_UDS_IO_TIMEOUT);
}

int main(void) {
    char directory[] = "/tmp/avic-uds-client-XXXXXX";
    char *created = mkdtemp(directory);
    CHECK(created != NULL);
    if (!created) return 1;
    test_ack_nack_and_response_binding(directory);
    test_peer_identity_and_deadline(directory);
    rmdir(directory);
    if (failures) {
        fprintf(stderr, "Worker UDS client tests failed: %d\n", failures);
        return 1;
    }
    puts("Worker UDS client tests passed");
    return 0;
}
