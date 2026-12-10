#define _DEFAULT_SOURCE
#include "tunneling_transport.h"

#include <arpa/inet.h>
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

static int failures;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

typedef struct {
    int socket_fd;
    uint16_t port;
    int result;
} knx_gateway_simulator;

static int send_to_peer(int fd, const struct sockaddr_in *peer,
                        const uint8_t *data, size_t length)
{
    ssize_t sent = sendto(fd, data, length, 0,
        (const struct sockaddr *)peer, (socklen_t)sizeof(*peer));
    return sent == (ssize_t)length;
}

static int receive_from_peer(int fd, uint8_t *buffer, size_t capacity,
                             struct sockaddr_in *peer, ssize_t *received)
{
    socklen_t peer_length = (socklen_t)sizeof(*peer);
    *received = recvfrom(fd, buffer, capacity, 0,
        (struct sockaddr *)peer, &peer_length);
    return *received >= 0;
}

static void *knx_gateway_thread(void *argument)
{
    knx_gateway_simulator *sim = (knx_gateway_simulator *)argument;
    uint8_t datagram[2048], response[64], tpdu[8], cemi[64], tunnel[128];
    size_t tpdu_length = 0, cemi_length = 0, tunnel_length = 0, response_length = 0;
    struct sockaddr_in peer;
    ssize_t received;
    avic_knxnetip_view packet;
    avic_knx_tunneling_ack ack;
    uint8_t connect_response[20] = {
        0x06, 0x10, 0x02, 0x06, 0x00, 0x14,
        0x07, 0x00, 0x08, 0x01, 127, 0, 0, 1,
        (uint8_t)(sim->port >> 8), (uint8_t)sim->port,
        0x04, 0x04, 0x11, 0x01
    };
    uint8_t disconnect_body[2] = {0x07, 0x00};
    int result = 1;

    if (!receive_from_peer(sim->socket_fd, datagram, sizeof(datagram), &peer, &received)
        || avic_knxnetip_decode(datagram, (size_t)received, &packet) != AVIC_KNX_OK
        || packet.service_type != 0x0205u) {
        result = 10;
        goto done;
    }
    if (!send_to_peer(sim->socket_fd, &peer, connect_response, sizeof(connect_response))) {
        result = 11;
        goto done;
    }
    if (avic_knx_dpt1_encode(1u, tpdu, sizeof(tpdu), &tpdu_length) != AVIC_KNX_OK
        || avic_knx_cemi_group_write_encode(0x1101u, 0x0002u,
            tpdu, tpdu_length, cemi, sizeof(cemi), &cemi_length) != AVIC_KNX_OK
        || avic_knx_tunnel_request_encode(0x07u, 0u,
            cemi, cemi_length, tunnel, sizeof(tunnel), &tunnel_length) != AVIC_KNX_OK) {
        result = 12;
        goto done;
    }
    /* Send the same sequence twice: the second packet must be ACKed as a
       duplicate without replacing the transport-owned TPDU view. */
    if (!send_to_peer(sim->socket_fd, &peer, tunnel, tunnel_length)
        || !send_to_peer(sim->socket_fd, &peer, tunnel, tunnel_length)) {
        result = 13;
        goto done;
    }
    for (unsigned i = 0; i < 2u; ++i) {
        if (!receive_from_peer(sim->socket_fd, datagram, sizeof(datagram), &peer, &received)
            || avic_knx_tunneling_ack_decode(datagram, (size_t)received, &ack) != AVIC_KNX_OK
            || ack.channel_id != 0x07u || ack.sequence != 0u || ack.status != 0u) {
            result = 14;
            goto done;
        }
    }

    /* Sequence 2 is stale: after accepting sequence 0, sequence 1 is expected. */
    if (avic_knx_tunnel_request_encode(0x07u, 2u, cemi, cemi_length,
            tunnel, sizeof(tunnel), &tunnel_length) != AVIC_KNX_OK
        || !send_to_peer(sim->socket_fd, &peer, tunnel, tunnel_length)) {
        result = 15;
        goto done;
    }

    if (!receive_from_peer(sim->socket_fd, datagram, sizeof(datagram), &peer, &received)
        || avic_knxnetip_decode(datagram, (size_t)received, &packet) != AVIC_KNX_OK
        || packet.service_type != 0x0209u) {
        result = 16;
        goto done;
    }
    if (avic_knxnetip_encode(0x020Au, disconnect_body, sizeof(disconnect_body),
            response, sizeof(response), &response_length) != AVIC_KNX_OK
        || !send_to_peer(sim->socket_fd, &peer, response, response_length)) {
        result = 17;
        goto done;
    }
    result = 0;

done:
    sim->result = result;
    return NULL;
}

int main(void)
{
    int socket_fd = -1;
    struct sockaddr_in address;
    socklen_t address_length = (socklen_t)sizeof(address);
    struct timeval timeout = {3, 0};
    knx_gateway_simulator simulator;
    pthread_t thread;
    avic_knx_tunnel_transport transport;
    avic_knx_cemi_view cemi;
    char source_ip[16] = {0};
    int duplicate = 0;
    uint8_t dpt_value = 0;
    int thread_started = 0;

    memset(&simulator, 0, sizeof(simulator));
    avic_knx_tunnel_init(&transport);
    socket_fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    CHECK(socket_fd >= 0);
    if (socket_fd < 0) goto cleanup;

    memset(&address, 0, sizeof(address));
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    address.sin_port = 0;
    CHECK(bind(socket_fd, (struct sockaddr *)&address, sizeof(address)) == 0);
    CHECK(getsockname(socket_fd, (struct sockaddr *)&address, &address_length) == 0);
    CHECK(setsockopt(socket_fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) == 0);
    if (failures) goto cleanup;
    simulator.socket_fd = socket_fd;
    simulator.port = ntohs(address.sin_port);
    simulator.result = -1;

    if (pthread_create(&thread, NULL, knx_gateway_thread, &simulator) != 0) {
        CHECK(0);
        goto cleanup;
    }
    thread_started = 1;

    CHECK(avic_knx_tunnel_open(&transport, "127.0.0.1", simulator.port, 1000u) == 1);
    if (!transport.connected) goto cleanup;

    CHECK(avic_knx_tunnel_poll(&transport, 1000u, &cemi, source_ip, &duplicate) == 1);
    CHECK(duplicate == 0);
    CHECK(strcmp(source_ip, "127.0.0.1") == 0);
    CHECK(cemi.destination_is_group == 1u);
    CHECK(cemi.destination_address == 0x0002u);
    CHECK(cemi.tpdu == transport.last_rx_tpdu);
    CHECK(cemi.tpdu_length == 2u);

    {
        volatile uint8_t stack_clobber[8192];
        for (size_t i = 0; i < sizeof(stack_clobber); ++i)
            stack_clobber[i] = (uint8_t)(i & 0xffu);
        CHECK(stack_clobber[sizeof(stack_clobber) - 1u] == 0xffu);
    }
    CHECK(avic_knx_dpt1_decode(cemi.tpdu, cemi.tpdu_length, &dpt_value) == AVIC_KNX_OK);
    CHECK(dpt_value == 1u);

    duplicate = 0;
    CHECK(avic_knx_tunnel_poll(&transport, 1000u, &cemi, source_ip, &duplicate) == 0);
    CHECK(duplicate == 1);

    duplicate = 0;
    CHECK(avic_knx_tunnel_poll(&transport, 1000u, &cemi, source_ip, &duplicate) == -1);
    avic_knx_tunnel_close(&transport);

cleanup:
    if (transport.socket_fd != -1) avic_knx_tunnel_close(&transport);
    if (thread_started) {
        (void)pthread_join(thread, NULL);
        CHECK(simulator.result == 0);
    }
    if (socket_fd >= 0) close(socket_fd);
    if (failures) {
        fprintf(stderr, "KNX tunneling transport E2E failed: %d\n", failures);
        return 1;
    }
    puts("KNX tunneling simulator E2E passed: CONNECT, TPDU lifetime, duplicate/stale sequence, ACK");
    return 0;
}
