#include "snmp_udp.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
typedef HANDLE test_thread;
#define THREAD_RETURN DWORD WINAPI
#else
#include <arpa/inet.h>
#include <pthread.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>
typedef pthread_t test_thread;
#define THREAD_RETURN void *
#endif

typedef struct { uint16_t port; int ready; } server_state;

static int make_server(server_state *state) {
    struct sockaddr_in addr;
#ifdef _WIN32
    SOCKET s = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    int len = (int)sizeof(addr);
    DWORD timeout = 3000;
#else
    int s = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    socklen_t len = (socklen_t)sizeof(addr);
    struct timeval timeout = {3, 0};
#endif
    if (s ==
#ifdef _WIN32
        INVALID_SOCKET
#else
        -1
#endif
       ) return -1;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;
    if (bind(s, (struct sockaddr *)&addr, sizeof(addr)) != 0 ||
        getsockname(s, (struct sockaddr *)&addr, &len) != 0) {
#ifdef _WIN32
        closesocket(s);
#else
        close(s);
#endif
        return -1;
    }
#ifdef _WIN32
    (void)setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, (const char *)&timeout,
                     (int)sizeof(timeout));
#else
    (void)setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout));
#endif
    state->port = ntohs(addr.sin_port);
    state->ready = 1;
    return (int)s;
}
static void close_server(int s) {
#ifdef _WIN32
    closesocket((SOCKET)(uintptr_t)(unsigned int)s);
#else
    close(s);
#endif
}
static THREAD_RETURN server_main(void *arg) {
    server_state *state = (server_state *)arg;
    int raw = make_server(state);
    if (raw < 0) return 1;
#ifdef _WIN32
    SOCKET s = (SOCKET)(uintptr_t)(unsigned int)raw;
#else
    int s = raw;
#endif
    for (int stage = 0; stage < 3; ++stage) {
        uint8_t buf[128];
        struct sockaddr_in peer;
#ifdef _WIN32
        int peer_len = (int)sizeof(peer);
        int n = recvfrom(s, (char *)buf, (int)sizeof(buf), 0,
                         (struct sockaddr *)&peer, &peer_len);
#else
        socklen_t peer_len = (socklen_t)sizeof(peer);
        ssize_t n = recvfrom(s, buf, sizeof(buf), 0,
                             (struct sockaddr *)&peer, &peer_len);
#endif
        if (n <= 0) break;
        if (stage == 0) {
            const uint8_t reply[] = {0x30u, 0x03u, 0x02u};
#ifdef _WIN32
            (void)sendto(s, (const char *)reply, (int)sizeof(reply), 0,
                         (struct sockaddr *)&peer, peer_len);
#else
            (void)sendto(s, reply, sizeof(reply), 0,
                         (struct sockaddr *)&peer, peer_len);
#endif
        } else if (stage == 2) {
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
    close_server(raw);
#ifdef _WIN32
    return 0;
#else
    return NULL;
#endif
}
int main(void) {
    avic_snmp_udp transport;
    server_state server = {0u, 0};
    uint8_t request[3] = {0x30u, 0x01u, 0x00u};
    uint8_t response[16];
    size_t response_length = 0;
#ifdef _WIN32
    WSADATA data;
    test_thread thread;
    if (WSAStartup(MAKEWORD(2, 2), &data) != 0) return 2;
#else
    test_thread thread;
#endif
    memset(&transport, 0, sizeof(transport));
    assert(avic_snmp_udp_open(NULL, "127.0.0.1", 161u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, NULL, 161u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", 0u, 100u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", 161u, 1u) ==
           AVIC_SNMP_UDP_INVALID_ARGUMENT);
#ifdef _WIN32
    thread = CreateThread(NULL, 0, server_main, &server, 0, NULL);
    assert(thread != NULL);
#else
    assert(pthread_create(&thread, NULL, server_main, &server) == 0);
#endif
    while (!server.ready) Sleep(1);
    assert(avic_snmp_udp_open(&transport, "127.0.0.1", server.port, 100u) ==
           AVIC_SNMP_UDP_OK);
    assert(avic_snmp_udp_exchange(&transport, request, sizeof(request),
                                  response, sizeof(response),
                                  &response_length) == AVIC_SNMP_UDP_OK);
    assert(response_length == 3u && response[0] == 0x30u);
    assert(avic_snmp_udp_exchange(&transport, request, sizeof(request),
                                  response, sizeof(response),
                                  &response_length) == AVIC_SNMP_UDP_TIMEOUT);
    assert(avic_snmp_udp_exchange(&transport, request, sizeof(request),
                                  response, 8u,
                                  &response_length) == AVIC_SNMP_UDP_LIMIT_EXCEEDED);
    avic_snmp_udp_close(&transport);
    assert(!transport.open);
    assert(avic_snmp_udp_exchange(&transport, request, sizeof(request),
                                  response, sizeof(response),
                                  &response_length) == AVIC_SNMP_UDP_INVALID_ARGUMENT);
#ifdef _WIN32
    (void)WaitForSingleObject(thread, 4000);
    CloseHandle(thread);
    WSACleanup();
#else
    (void)pthread_join(thread, NULL);
#endif
    puts("SNMP UDP loopback integration tests passed");
    return 0;
}
