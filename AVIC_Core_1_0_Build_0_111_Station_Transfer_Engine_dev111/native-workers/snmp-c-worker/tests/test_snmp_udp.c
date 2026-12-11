#include "snmp_udp.h"
#include "snmp_ber.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
typedef SOCKET test_socket;
typedef HANDLE test_thread;
#define THREAD_RETURN DWORD WINAPI
#define TEST_INVALID_SOCKET INVALID_SOCKET
#else
#include <arpa/inet.h>
#include <pthread.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>
typedef int test_socket;
typedef pthread_t test_thread;
#define THREAD_RETURN void *
#define TEST_INVALID_SOCKET (-1)
#endif
typedef struct { uint16_t port; test_socket socket; int completed_stages; } server_state;
static int make_server(server_state *state) {
    struct sockaddr_in addr;
#ifdef _WIN32
    int len = (int)sizeof(addr);
    DWORD timeout = 3000;
#else
    socklen_t len = (socklen_t)sizeof(addr);
    struct timeval timeout = {3, 0};
#endif
    test_socket s = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (s == TEST_INVALID_SOCKET) return 0;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(s, (struct sockaddr *)&addr, sizeof(addr)) != 0 ||
        getsockname(s, (struct sockaddr *)&addr, &len) != 0) {
#ifdef _WIN32
        closesocket(s);
#else
        close(s);
#endif
        return 0;
    }
#ifdef _WIN32
    (void)setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, (const char *)&timeout,
                     (int)sizeof(timeout));
#else
    (void)setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout));
#endif
    state->port = ntohs(addr.sin_port);
    state->socket = s;
    return 1;
}
static int wait_for_packet(test_socket socket_value) {
    fd_set read_set;
    struct timeval timeout;
    FD_ZERO(&read_set);
    FD_SET(socket_value, &read_set);
    timeout.tv_sec = 3;
    timeout.tv_usec = 0;
#ifdef _WIN32
    return select(0, &read_set, NULL, NULL, &timeout) > 0;
#else
    return select(socket_value + 1, &read_set, NULL, NULL, &timeout) > 0;
#endif
}

static THREAD_RETURN server_main(void *arg) {
    server_state *state = (server_state *)arg;
    test_socket s = state->socket;
    for (int stage = 0; stage < 4; ++stage) {
        uint8_t buf[128];
        struct sockaddr_in peer;
#ifdef _WIN32
        int peer_len = (int)sizeof(peer);
        int n;
        if (!wait_for_packet(s)) break;
        n = recvfrom(s, (char *)buf, (int)sizeof(buf), 0,
                     (struct sockaddr *)&peer, &peer_len);
#else
        socklen_t peer_len = (socklen_t)sizeof(peer);
        ssize_t n;
        if (!wait_for_packet(s)) break;
        n = recvfrom(s, buf, sizeof(buf), 0,
                     (struct sockaddr *)&peer, &peer_len);
#endif
        if (n <= 0) break;
        state->completed_stages++;
        if (stage == 0 || stage == 1) {
            const uint8_t reply[] = {0x30,0x2d,0x02,0x01,0x01,0x04,0x06,'p','u','b','l','i','c',0xa2,0x20,0x02,0x01,0x2a,0x02,0x01,0x00,0x02,0x01,0x00,0x30,0x15,0x30,0x13,0x06,0x08,0x2b,0x06,0x01,0x02,0x01,0x01,0x03,0x00,0x43,0x07,1,2,3,4,5,6,7};
            if (n < 2 || buf[0] != 0x30u) break;
#ifdef _WIN32
            (void)sendto(s, (const char *)reply, (int)sizeof(reply), 0,
                         (struct sockaddr *)&peer, peer_len);
#else
            (void)sendto(s, reply, sizeof(reply), 0,
                         (struct sockaddr *)&peer, peer_len);
#endif
        } else if (stage == 3) {
            uint8_t oversized[64];
            memset(oversized, 0x5a, sizeof(oversized));
#ifdef _WIN32
            (void)sendto(s, (const char *)oversized, (int)sizeof(oversized), 0,
                         (struct sockaddr *)&peer, peer_len);
#else
            (void)sendto(s, oversized, sizeof(oversized), 0,
                         (struct sockaddr *)&peer, peer_len);
#endif
        }
    }
#ifdef _WIN32
    closesocket(s);
    return 0;
#else
    close(s);
    return NULL;
#endif
}
int main(void) {
    avic_snmp_udp transport;
    server_state server;
    test_socket rogue;
    avic_snmp_oid oid = {{1,3,6,1,2,1,1,3,0},9};
    avic_snmp_response decoded;
    uint8_t request[2048], response[256];
    size_t request_length = 0, response_length = 0;
#ifdef _WIN32
    WSADATA data;
    test_thread thread;
    if (WSAStartup(MAKEWORD(2, 2), &data) != 0) return 2;
#else
    test_thread thread;
#endif
    memset(&transport, 0, sizeof(transport));
    avic_snmp_udp_init(&transport);
    memset(&server, 0, sizeof(server));
    assert(avic_snmp_build_get_v2c("public", 42, &oid, request,
                                   sizeof(request), &request_length) == AVIC_SNMP_OK);
    assert(request_length > 20u && request[0] == 0x30u);
    assert(avic_snmp_udp_open(NULL, "127.0.0.1", 161u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, NULL, 161u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", 0u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", 161u, 1u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(make_server(&server));
#ifdef _WIN32
    thread = CreateThread(NULL, 0, server_main, &server, 0, NULL);
    assert(thread != NULL);
#else
    assert(pthread_create(&thread, NULL, server_main, &server) == 0);
#endif
    { struct sockaddr_in resolved; avic_snmp_udp resolved_transport;
      memset(&resolved,0,sizeof(resolved)); resolved.sin_family=AF_INET; resolved.sin_addr.s_addr=htonl(INADDR_LOOPBACK);
      avic_snmp_udp_init(&resolved_transport);
      assert(avic_snmp_udp_open_resolved(&resolved_transport,(const struct sockaddr *)&resolved,sizeof(resolved),server.port,100u)==AVIC_SNMP_UDP_OK);
      assert(avic_snmp_udp_exchange(&resolved_transport,request,request_length,response,sizeof(response),&response_length)==AVIC_SNMP_UDP_OK);
      memset(&decoded,0,sizeof(decoded)); assert(avic_snmp_decode_response_v2c(response,response_length,"public",42,&oid,&decoded)==AVIC_SNMP_OK);
      avic_snmp_udp_close(&resolved_transport); assert(!resolved_transport.open); }
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", server.port, 100u) ==
           AVIC_SNMP_UDP_OK);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", server.port, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_exchange(&transport, request, request_length,
                                  response, sizeof(response),
                                  &response_length) == AVIC_SNMP_UDP_OK);
    memset(&decoded, 0, sizeof(decoded));
    assert(avic_snmp_decode_response_v2c(response, response_length, "public",
                                         42, &oid, &decoded) == AVIC_SNMP_OK);
    assert(decoded.value_tag == 0x43u && decoded.value_length == 7u);
    assert(avic_snmp_udp_last_native_error(&transport) == 0);
    {
        struct sockaddr_in target;
        const uint8_t forged[] = {0x30u, 0x00u};
        uint16_t local_port = avic_snmp_udp_local_port(&transport);
        assert(local_port != 0u);
        rogue = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
        assert(rogue != TEST_INVALID_SOCKET);
        memset(&target, 0, sizeof(target));
        target.sin_family = AF_INET;
        target.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        target.sin_port = htons(local_port);
#ifdef _WIN32
        assert(sendto(rogue, (const char *)forged, (int)sizeof(forged), 0,
                      (struct sockaddr *)&target, (int)sizeof(target)) ==
               (int)sizeof(forged));
        closesocket(rogue);
#else
        assert(sendto(rogue, forged, sizeof(forged), 0,
                      (struct sockaddr *)&target, sizeof(target)) ==
               (ssize_t)sizeof(forged));
        close(rogue);
#endif
    }
    assert(avic_snmp_udp_exchange(&transport, request, request_length,
                                  response, sizeof(response),
                                  &response_length) == AVIC_SNMP_UDP_TIMEOUT);
    assert(avic_snmp_udp_last_native_error(&transport) != 0);
    assert(avic_snmp_udp_classify_error(avic_snmp_udp_last_native_error(&transport)) ==
           AVIC_SNMP_ERROR_RETRYABLE);
    assert(avic_snmp_udp_exchange(&transport, request, request_length,
                                  response, 8u,
                                  &response_length) == AVIC_SNMP_UDP_LIMIT_EXCEEDED);
    assert(avic_snmp_udp_classify_error(avic_snmp_udp_last_native_error(&transport)) ==
           AVIC_SNMP_ERROR_TERMINAL);
    avic_snmp_udp_close(&transport);
    assert(!transport.open);
    assert(avic_snmp_udp_exchange(&transport, request, request_length,
                                  response, sizeof(response),
                                  &response_length) == AVIC_SNMP_UDP_INVALID_ARGUMENT);
#ifdef _WIN32
    assert(WaitForSingleObject(thread, 15000) == WAIT_OBJECT_0);
    CloseHandle(thread);
    assert(server.completed_stages == 4);
    WSACleanup();
#else
    assert(pthread_join(thread, NULL) == 0);
    assert(server.completed_stages == 4);
#endif
    puts("SNMP UDP loopback integration tests passed");
    return 0;
}
