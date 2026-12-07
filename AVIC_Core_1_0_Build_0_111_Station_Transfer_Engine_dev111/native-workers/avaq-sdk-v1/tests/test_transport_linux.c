#define _GNU_SOURCE
#include "avic_avaq_transport_v1.h"

#include <assert.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

typedef struct server_args { int listener; } server_args;

static uint64_t current_start_token(void) {
    char path[64], line[4096], *close, *save = NULL, *token;
    snprintf(path, sizeof(path), "/proc/%u/stat", (unsigned)getpid());
    FILE *file = fopen(path, "r");
    assert(file);
    assert(fgets(line, sizeof(line), file));
    fclose(file);
    close = strrchr(line, ')');
    assert(close);
    unsigned field = 0;
    token = strtok_r(close + 1, " ", &save);
    while (token) {
        if (field == 19) return (uint64_t)strtoull(token, NULL, 10);
        ++field;
        token = strtok_r(NULL, " ", &save);
    }
    assert(!"process start token missing");
    return 0;
}

static void *server_main(void *opaque) {
    server_args *args = (server_args *)opaque;
    int fd = accept(args->listener, NULL, NULL);
    assert(fd >= 0);
    uint8_t frame[256];
    size_t offset = 0;
    while (offset < AVIC_AVAQ_HEADER_SIZE) {
        ssize_t n = recv(fd, frame + offset, AVIC_AVAQ_HEADER_SIZE - offset, 0);
        assert(n > 0); offset += (size_t)n;
    }
    uint32_t payload = ((uint32_t)frame[16] << 24) | ((uint32_t)frame[17] << 16)
                     | ((uint32_t)frame[18] << 8) | frame[19];
    assert(payload <= sizeof(frame) - AVIC_AVAQ_HEADER_SIZE);
    while (offset < AVIC_AVAQ_HEADER_SIZE + payload) {
        ssize_t n = recv(fd, frame + offset, AVIC_AVAQ_HEADER_SIZE + payload - offset, 0);
        assert(n > 0); offset += (size_t)n;
    }
    avic_avaq_frame_view request;
    assert(avic_avaq_decode(frame, offset, &request) == AVIC_AVAQ_OK);
    uint8_t response[64];
    size_t response_length = 0;
    static const uint8_t body[] = "{}";
    assert(avic_avaq_encode(response, sizeof(response), AVIC_AVAQ_DISPATCH_ACCEPTED,
        1, request.correlation_id, body, sizeof(body)-1, &response_length) == AVIC_AVAQ_OK);
    offset = 0;
    while (offset < response_length) {
        ssize_t n = send(fd, response + offset, response_length - offset, 0);
        assert(n > 0); offset += (size_t)n;
    }
    close(fd);
    return NULL;
}

int main(void) {
    char directory[] = "/tmp/avic-avaq-test-XXXXXX";
    assert(mkdtemp(directory));
    assert(chmod(directory, 0700) == 0);
    char path[sizeof(((struct sockaddr_un *)0)->sun_path)];
    assert(snprintf(path, sizeof(path), "%s/worker.sock", directory) > 0);

    int listener = socket(AF_UNIX, SOCK_STREAM, 0);
    assert(listener >= 0);
    struct sockaddr_un address;
    memset(&address, 0, sizeof(address));
    address.sun_family = AF_UNIX;
    assert(strlen(path) < sizeof(address.sun_path));
    strcpy(address.sun_path, path);
    assert(bind(listener, (struct sockaddr *)&address, sizeof(address)) == 0);
    assert(chmod(path, 0600) == 0);
    assert(listen(listener, 1) == 0);

    server_args args = { listener };
    pthread_t thread;
    assert(pthread_create(&thread, NULL, server_main, &args) == 0);

    avic_avaq_client_config config = {
        .endpoint = path,
        .expected_server_pid = (uint32_t)getpid(),
        .expected_server_start_token = current_start_token(),
        .expected_server_uid = (uint32_t)getuid(),
        .expected_server_gid = (uint32_t)getgid(),
        .connect_timeout_ms = 2000,
        .io_timeout_ms = 2000
    };
    avic_avaq_client *client = NULL;
    assert(avic_avaq_client_connect(&config, &client) == AVIC_AVAQ_OK);
    uint8_t request[64];
    size_t request_length = 0;
    static const uint8_t body[] = "{}";
    assert(avic_avaq_encode(request, sizeof(request), AVIC_AVAQ_READ_REQUEST,
        1, 42, body, sizeof(body)-1, &request_length) == AVIC_AVAQ_OK);
    assert(avic_avaq_client_send(client, request, request_length) == AVIC_AVAQ_OK);

    uint8_t response[128];
    avic_avaq_frame_view view;
    assert(avic_avaq_client_receive(client, response, sizeof(response), &view) == AVIC_AVAQ_OK);
    assert(view.kind == AVIC_AVAQ_DISPATCH_ACCEPTED);
    assert(view.correlation_id == 42);
    avic_avaq_client_close(client);
    assert(pthread_join(thread, NULL) == 0);
    close(listener);
    unlink(path);
    rmdir(directory);

    config.expected_server_start_token++;
    assert(avic_avaq_client_connect(&config, &client) == AVIC_AVAQ_IO_ERROR);
    puts("AVIC AVAQ Linux UDS transport tests passed");
    return 0;
}
