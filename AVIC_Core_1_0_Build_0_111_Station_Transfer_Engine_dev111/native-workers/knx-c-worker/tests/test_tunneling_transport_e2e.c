#define _DEFAULT_SOURCE
#include "tunneling_transport.h"

#ifdef _WIN32
#include <windows.h>
typedef SOCKET test_socket_t;
typedef int test_socklen_t;
typedef HANDLE test_thread_t;
#define TEST_INVALID_SOCKET INVALID_SOCKET
#define TEST_CLOSE_SOCKET closesocket
#define TEST_THREAD_CALL WINAPI
#else
#include <arpa/inet.h>
#include <pthread.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>
typedef int test_socket_t;
typedef socklen_t test_socklen_t;
typedef pthread_t test_thread_t;
#define TEST_INVALID_SOCKET (-1)
#define TEST_CLOSE_SOCKET close
#define TEST_THREAD_CALL
#endif

#include <stdio.h>
#include <string.h>

static int failures;
#define CHECK(expr) do { if (!(expr)) { \
    fprintf(stderr, "FAIL %s:%d: %s\\n", __FILE__, __LINE__, #expr); \
    ++failures; \
} } while (0)

typedef struct {
    test_socket_t socket_fd;
    uint16_t port;
    int result;
} knx_gateway_simulator;

static int send_to_peer(test_socket_t fd, const struct sockaddr_in *peer,
                        const uint8_t *data, size_t length)
{
    int sent = (int)sendto(fd, (const char *)data, (int)length, 0,
        (const struct sockaddr *)peer, (test_socklen_t)sizeof(*peer));
    return sent == (int)length;
}

static int receive_from_peer(test_socket_t fd, uint8_t *buffer, size_t capacity,
                             struct sockaddr_in *peer, int *received)
{
    test_socklen_t peer_length = (test_socklen_t)sizeof(*peer);
    *received = (int)recvfrom(fd, (char *)buffer, (int)capacity, 0,
        (struct sockaddr *)peer, &peer_length);
    return *received >= 0;
}

#ifdef _WIN32
static DWORD TEST_THREAD_CALL knx_gateway_thread(void *argument)
#else
static void *knx_gateway_thread(void *argument)
#endif
{
    knx_gateway_simulator *sim = (knx_gateway_simulator *)argument;
    uint8_t datagram[2048], response[64], tpdu[8], cemi[64], tunnel[128];
    size_t tpdu_length = 0, cemi_length = 0, tunnel_length = 0, response_length = 0;
    struct sockaddr_in peer;
    int received;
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
    /* Duplicate sequence is ACKed but must not be published twice. */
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

    /* Sequence 2 is out of order after sequence 0; the client must discard it
       without ACK, then continue with the normal disconnect handshake. */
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
    return 0;
}

static int start_gateway_thread(test_thread_t *thread, knx_gateway_simulator *sim)
{
#ifdef _WIN32
    *thread = CreateThread(NULL, 0, knx_gateway_thread, sim, 0, NULL);
    return *thread != NULL;
#else
    return pthread_create(thread, NULL, knx_gateway_thread, sim) == 0;
#endif
}

static int join_gateway_thread(test_thread_t thread)
{
#ifdef _WIN32
    DWORD result = WaitForSingleObject(thread, 5000u);
    CloseHandle(thread);
    return result == WAIT_OBJECT_0;
#else
    return pthread_join(thread, NULL) == 0;
#endif
}

int main(void)
{
#ifdef _WIN32
    WSADATA winsock_data;
    if (WSAStartup(MAKEWORD(2, 2), &winsock_data) != 0) return 2;
#endif
    test_socket_t socket_fd = TEST_INVALID_SOCKET;
    struct sockaddr_in address;
    test_socklen_t address_length = (test_socklen_t)sizeof(address);
#ifdef _WIN32
    DWORD receive_timeout_ms = 3000u;
#else
    struct timeval receive_timeout = {3, 0};
#endif
    knx_gateway_simulator simulator;
    test_thread_t thread;
    avic_knx_tunnel_transport transport;
    avic_knx_cemi_view cemi;
    char source_ip[16] = {0};
    int duplicate = 0;
    uint8_t dpt_value = 0;
    int thread_started = 0;

    memset(&simulator, 0, sizeof(simulator));
    avic_knx_tunnel_init(&transport);
    socket_fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    CHECK(socket_fd != TEST_INVALID_SOCKET);
    if (socket_fd == TEST_INVALID_SOCKET) goto cleanup;

    memset(&address, 0, sizeof(address));
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    address.sin_port = 0;
    CHECK(bind(socket_fd, (struct sockaddr *)&address, (test_socklen_t)sizeof(address)) == 0);
    CHECK(getsockname(socket_fd, (struct sockaddr *)&address, &address_length) == 0);
#ifdef _WIN32
    CHECK(setsockopt(socket_fd, SOL_SOCKET, SO_RCVTIMEO,
        (const char *)&receive_timeout_ms, (int)sizeof(receive_timeout_ms)) == 0);
#else
    CHECK(setsockopt(socket_fd, SOL_SOCKET, SO_RCVTIMEO,
        (const char *)&receive_timeout, (test_socklen_t)sizeof(receive_timeout)) == 0);
#endif
    if (failures) goto cleanup;
    simulator.socket_fd = socket_fd;
    simulator.port = ntohs(address.sin_port);
    simulator.result = -1;

    CHECK(start_gateway_thread(&thread, &simulator));
    if (failures) goto cleanup;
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
    if (transport.socket_fd != TEST_INVALID_SOCKET) avic_knx_tunnel_close(&transport);
    if (thread_started) {
        CHECK(join_gateway_thread(thread));
        CHECK(simulator.result == 0);
    }
    if (socket_fd != TEST_INVALID_SOCKET) TEST_CLOSE_SOCKET(socket_fd);
#ifdef _WIN32
    WSACleanup();
#endif
    if (failures) {
        fprintf(stderr, "KNX tunneling transport E2E failed: %d\n", failures);
        return 1;
    }
    puts("KNX tunneling simulator E2E passed: CONNECT, TPDU lifetime, duplicate/stale sequence, ACK");
    return 0;
}
