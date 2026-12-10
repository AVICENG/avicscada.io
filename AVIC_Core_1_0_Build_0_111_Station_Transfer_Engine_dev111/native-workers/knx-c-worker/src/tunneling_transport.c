#define _DEFAULT_SOURCE
#define _POSIX_C_SOURCE 200809L
#include "tunneling_transport.h"

#include <string.h>
#include <time.h>
#ifdef _WIN32
#include <windows.h>
#include <ws2tcpip.h>
#else
#include <sys/types.h>
#include <sys/socket.h>
#include <sys/select.h>
#include <unistd.h>
#include <arpa/inet.h>
#endif

#define KNXNETIP_TUNNELING_REQUEST 0x0420u
#ifndef _WIN32
#define SOCKET_ERROR (-1)
#endif

#ifdef _WIN32
#define KNX_INVALID_SOCKET INVALID_SOCKET
#define KNX_CLOSE_SOCKET closesocket
#else
#define KNX_INVALID_SOCKET (-1)
#define KNX_CLOSE_SOCKET close
#endif

static int wait_readable(avic_knx_socket_t fd, unsigned timeout_ms)
{
    fd_set read_set;
    struct timeval timeout;
    FD_ZERO(&read_set);
    FD_SET(fd, &read_set);
    timeout.tv_sec = (long)(timeout_ms / 1000u);
    timeout.tv_usec = (long)((timeout_ms % 1000u) * 1000u);
#ifdef _WIN32
    return select(0, &read_set, NULL, NULL, &timeout);
#else
    return select(fd + 1, &read_set, NULL, NULL, &timeout);
#endif
}

static int receive_datagram(avic_knx_tunnel_transport *transport,
                            uint8_t *buffer, size_t capacity,
                            unsigned timeout_ms, struct sockaddr_in *peer)
{
#ifdef _WIN32
    int peer_length = (int)sizeof(*peer);
#else
    socklen_t peer_length = (socklen_t)sizeof(*peer);
#endif
    int ready = wait_readable(transport->socket_fd, timeout_ms);
    if (ready <= 0) return ready;
    return (int)recvfrom(transport->socket_fd, (char *)buffer, (int)capacity, 0,
                         (struct sockaddr *)peer, &peer_length);
}

static int send_datagram(avic_knx_tunnel_transport *transport,
                         const struct sockaddr_in *endpoint,
                         const uint8_t *buffer, size_t length)
{
    int sent = (int)sendto(transport->socket_fd, (const char *)buffer, (int)length, 0,
                           (const struct sockaddr *)endpoint, (int)sizeof(*endpoint));
    return sent == (int)length;
}

static int endpoint_equal(const struct sockaddr_in *left, const struct sockaddr_in *right)
{
    return left->sin_family == right->sin_family &&
           left->sin_addr.s_addr == right->sin_addr.s_addr &&
           left->sin_port == right->sin_port;
}

static int enqueue_pending(avic_knx_tunnel_transport *transport, const uint8_t *data, size_t length,
                          const struct sockaddr_in *peer)
{
    if (length == 0u || length > AVIC_KNX_PENDING_MAX_DATAGRAM ||
        transport->pending_count >= AVIC_KNX_PENDING_CAPACITY) return 0;
    unsigned index = transport->pending_write_index;
    memcpy(transport->pending_datagrams[index], data, length);
    transport->pending_lengths[index] = length;
    transport->pending_peers[index] = *peer;
    transport->pending_write_index = (index + 1u) % AVIC_KNX_PENDING_CAPACITY;
    transport->pending_count++;
    return 1;
}

static int dequeue_pending(avic_knx_tunnel_transport *transport, uint8_t *data, size_t capacity,
                          struct sockaddr_in *peer)
{
    if (transport->pending_count == 0u) return 0;
    unsigned index = transport->pending_read_index;
    size_t length = transport->pending_lengths[index];
    if (length > capacity) return -1;
    memcpy(data, transport->pending_datagrams[index], length);
    *peer = transport->pending_peers[index];
    transport->pending_lengths[index] = 0u;
    transport->pending_read_index = (index + 1u) % AVIC_KNX_PENDING_CAPACITY;
    transport->pending_count--;
    return (int)length;
}

void avic_knx_tunnel_init(avic_knx_tunnel_transport *transport)
{
    if (transport == NULL) return;
    memset(transport, 0, sizeof(*transport));
    transport->socket_fd = KNX_INVALID_SOCKET;
}

int avic_knx_tunnel_open(avic_knx_tunnel_transport *transport,
                         const char *remote_ipv4, uint16_t remote_port,
                         unsigned timeout_ms)
{
    avic_knx_socket_t probe;
    struct sockaddr_in local, peer;
    uint8_t request[32], response_bytes[AVIC_KNXNETIP_MAX_DATAGRAM];
    size_t request_length = 0;
    avic_knx_connect_response response;
    int received;
    struct in_addr remote_address;
    if (transport == NULL || remote_ipv4 == NULL || remote_port == 0u ||
        timeout_ms < 100u || timeout_ms > 10000u) return 0;
    avic_knx_tunnel_init(transport);
    if (inet_pton(AF_INET, remote_ipv4, &remote_address) != 1) return 0;
    memset(&transport->remote_endpoint, 0, sizeof(transport->remote_endpoint));
    transport->remote_endpoint.sin_family = AF_INET;
    transport->remote_endpoint.sin_addr = remote_address;
    transport->remote_endpoint.sin_port = htons(remote_port);

    /* A temporary connected UDP socket discovers the selected local interface.
       The actual session socket remains unconnected so it can receive the server's
       separately advertised data endpoint port. */
    probe = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (probe == KNX_INVALID_SOCKET) return 0;
    if (connect(probe, (struct sockaddr *)&transport->remote_endpoint,
                (int)sizeof(transport->remote_endpoint)) == SOCKET_ERROR) {
        KNX_CLOSE_SOCKET(probe); return 0;
    }
#ifdef _WIN32
    int local_length = (int)sizeof(local);
#else
    socklen_t local_length = (socklen_t)sizeof(local);
#endif
    memset(&local, 0, sizeof(local));
    if (getsockname(probe, (struct sockaddr *)&local, &local_length) == SOCKET_ERROR) {
        KNX_CLOSE_SOCKET(probe); return 0;
    }
    memcpy(transport->local_ip, &local.sin_addr.s_addr, 4u);
    KNX_CLOSE_SOCKET(probe);

    transport->socket_fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (transport->socket_fd == KNX_INVALID_SOCKET) return 0;
    memset(&local, 0, sizeof(local));
    local.sin_family = AF_INET;
    local.sin_addr.s_addr = htonl(INADDR_ANY);
    local.sin_port = 0;
    if (bind(transport->socket_fd, (struct sockaddr *)&local, (int)sizeof(local)) == SOCKET_ERROR) {
        avic_knx_tunnel_close(transport); return 0;
    }
#ifdef _WIN32
    local_length = (int)sizeof(local);
#else
    local_length = (socklen_t)sizeof(local);
#endif
    if (getsockname(transport->socket_fd, (struct sockaddr *)&local, &local_length) == SOCKET_ERROR) {
        avic_knx_tunnel_close(transport); return 0;
    }
    transport->local_port = ntohs(local.sin_port);
    if (avic_knx_connect_request_encode(transport->local_ip, transport->local_port,
            request, sizeof(request), &request_length) != AVIC_KNX_OK ||
        !send_datagram(transport, &transport->remote_endpoint, request, request_length)) {
        avic_knx_tunnel_close(transport); return 0;
    }
    received = receive_datagram(transport, response_bytes, sizeof(response_bytes), timeout_ms, &peer);
    if (received <= 0 || !endpoint_equal(&peer, &transport->remote_endpoint) ||
        avic_knx_connect_response_decode(response_bytes, (size_t)received, &response) != AVIC_KNX_OK ||
        response.status != 0u || response.channel_id == 0u) {
        avic_knx_tunnel_close(transport); return 0;
    }
    transport->channel_id = response.channel_id;
    transport->individual_address = response.individual_address;
    memset(&transport->data_endpoint, 0, sizeof(transport->data_endpoint));
    transport->data_endpoint.sin_family = AF_INET;
    memcpy(&transport->data_endpoint.sin_addr.s_addr, response.data_endpoint.address, 4u);
    transport->data_endpoint.sin_port = htons(response.data_endpoint.port);
    if (transport->data_endpoint.sin_addr.s_addr != htonl(INADDR_ANY) &&
        transport->data_endpoint.sin_addr.s_addr != transport->remote_endpoint.sin_addr.s_addr) {
        avic_knx_tunnel_close(transport);
        return 0;
    }
    if (transport->data_endpoint.sin_addr.s_addr == htonl(INADDR_ANY))
        transport->data_endpoint.sin_addr = transport->remote_endpoint.sin_addr;
    if (transport->data_endpoint.sin_port == 0)
        transport->data_endpoint.sin_port = transport->remote_endpoint.sin_port;
    transport->next_rx_sequence = 0u;
    transport->have_rx_sequence = 0;
    transport->connected = 1;
    transport->last_keepalive_ms = 0u;
    return 1;
}

static uint64_t monotonic_milliseconds(void)
{
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec value;
    if (clock_gettime(CLOCK_MONOTONIC, &value) != 0) return 0u;
    return (uint64_t)value.tv_sec * 1000u + (uint64_t)value.tv_nsec / 1000000u;
#endif
}

int avic_knx_tunnel_keepalive(avic_knx_tunnel_transport *transport, unsigned timeout_ms)
{
    uint8_t request[24], response[AVIC_KNXNETIP_MAX_DATAGRAM];
    size_t request_length = 0;
    struct sockaddr_in peer;
    avic_knxnetip_view packet;
    int received;
    if (transport == NULL || !transport->connected || timeout_ms < 100u || timeout_ms > 5000u)
        return 0;
    if (avic_knx_connection_state_request_encode(transport->local_ip, transport->local_port,
            transport->channel_id, request, sizeof(request), &request_length) != AVIC_KNX_OK ||
        !send_datagram(transport, &transport->remote_endpoint, request, request_length)) {
        transport->connected = 0;
        return 0;
    }
    uint64_t deadline = monotonic_milliseconds() + timeout_ms;
    for (;;) {
        uint64_t now = monotonic_milliseconds();
        if (now >= deadline) { transport->connected = 0; return 0; }
        unsigned remaining = (unsigned)(deadline - now);
        received = receive_datagram(transport, response, sizeof(response), remaining, &peer);
        if (received <= 0) { transport->connected = 0; return 0; }
        if (avic_knxnetip_decode(response, (size_t)received, &packet) != AVIC_KNX_OK) continue;
        if (packet.service_type == KNXNETIP_TUNNELING_REQUEST &&
            endpoint_equal(&peer, &transport->data_endpoint)) {
            if (!enqueue_pending(transport, response, (size_t)received, &peer)) {
                transport->connected = 0;
                return 0;
            }
            continue;
        }
        if (packet.service_type == 0x0208u && endpoint_equal(&peer, &transport->remote_endpoint) &&
            packet.body_length == 2u && packet.body[0] == transport->channel_id && packet.body[1] == 0u) {
            transport->last_keepalive_ms = monotonic_milliseconds();
            return 1;
        }
    }
}

avic_knx_tunnel_send_result avic_knx_tunnel_send_cemi(avic_knx_tunnel_transport *transport,
                                                        const uint8_t *cemi, size_t cemi_length,
                                                        unsigned timeout_ms)
{
    uint8_t request[AVIC_KNXNETIP_MAX_DATAGRAM];
    uint8_t response[AVIC_KNXNETIP_MAX_DATAGRAM];
    size_t request_length = 0;
    struct sockaddr_in peer;
    avic_knxnetip_view packet;
    avic_knx_tunneling_ack ack;
    int received;
    if (transport == NULL || !transport->connected)
        return AVIC_KNX_SEND_NOT_CONNECTED;
    if (cemi == NULL || timeout_ms < 100u || timeout_ms > 5000u ||
        avic_knx_cemi_decode(cemi, cemi_length, &(avic_knx_cemi_view){0}) != AVIC_KNX_OK)
        return AVIC_KNX_SEND_INVALID_FRAME;
    if (avic_knx_tunnel_request_encode(transport->channel_id, transport->next_tx_sequence,
            cemi, cemi_length, request, sizeof(request), &request_length) != AVIC_KNX_OK)
        return AVIC_KNX_SEND_INVALID_FRAME;
    if (!send_datagram(transport, &transport->data_endpoint, request, request_length))
        return AVIC_KNX_SEND_IO_ERROR;

    uint64_t deadline = monotonic_milliseconds() + timeout_ms;
    for (;;) {
        uint64_t now = monotonic_milliseconds();
        if (now >= deadline) {
            /* The router may have accepted the datagram; never retry a field
               write here. Fence the channel and let Command Engine await readback. */
            transport->connected = 0;
            return AVIC_KNX_SEND_TIMEOUT_UNCERTAIN;
        }
        received = receive_datagram(transport, response, sizeof(response),
                                    (unsigned)(deadline - now), &peer);
        if (received <= 0) {
            transport->connected = 0;
            return AVIC_KNX_SEND_TIMEOUT_UNCERTAIN;
        }
        if (!endpoint_equal(&peer, &transport->data_endpoint) ||
            avic_knxnetip_decode(response, (size_t)received, &packet) != AVIC_KNX_OK)
            continue;
        if (packet.service_type == KNXNETIP_TUNNELING_REQUEST) {
            if (!enqueue_pending(transport, response, (size_t)received, &peer)) {
                transport->connected = 0;
                return AVIC_KNX_SEND_IO_ERROR;
            }
            continue;
        }
        if (packet.service_type != 0x0421u ||
            avic_knx_tunneling_ack_decode(response, (size_t)received, &ack) != AVIC_KNX_OK)
            continue;
        if (ack.channel_id != transport->channel_id || ack.sequence != transport->next_tx_sequence)
            continue;
        if (ack.status != 0u) {
            transport->connected = 0;
            return AVIC_KNX_SEND_PROTOCOL_NACK;
        }
        transport->next_tx_sequence++;
        return AVIC_KNX_SEND_ACKED;
    }
}

int avic_knx_tunnel_poll(avic_knx_tunnel_transport *transport,
                         unsigned timeout_ms, avic_knx_cemi_view *cemi,
                         char source_ip[16], int *duplicate)
{
    uint8_t datagram[AVIC_KNXNETIP_MAX_DATAGRAM], ack[16];
    size_t ack_length = 0;
    struct sockaddr_in peer;
    avic_knx_tunneling_view tunnel;
    avic_knxnetip_view packet;
    int received;
    avic_knx_status status;
    if (transport == NULL || cemi == NULL || source_ip == NULL || duplicate == NULL ||
        !transport->connected || timeout_ms == 0u || timeout_ms > 5000u) return -1;
    *duplicate = 0;
    uint64_t now_ms = monotonic_milliseconds();
    if (transport->last_keepalive_ms == 0u) transport->last_keepalive_ms = now_ms;
    if (now_ms > transport->last_keepalive_ms && now_ms - transport->last_keepalive_ms >= 60000u &&
        !avic_knx_tunnel_keepalive(transport, 1500u)) return -1;
    received = dequeue_pending(transport, datagram, sizeof(datagram), &peer);
    if (received == 0) received = receive_datagram(transport, datagram, sizeof(datagram), timeout_ms, &peer);
    if (received == 0) return 0;
    if (received < 0 || !endpoint_equal(&peer, &transport->data_endpoint)) return -1;
    status = avic_knxnetip_decode(datagram, (size_t)received, &packet);
    if (status != AVIC_KNX_OK || packet.service_type != KNXNETIP_TUNNELING_REQUEST) return -1;
    status = avic_knx_tunneling_decode(datagram, (size_t)received, &tunnel);
    if (status != AVIC_KNX_OK || tunnel.channel_id != transport->channel_id) return -1;

    if (transport->have_rx_sequence && tunnel.sequence == (uint8_t)(transport->next_rx_sequence - 1u)) {
        *duplicate = 1;
        if (avic_knx_tunneling_ack_encode(transport->channel_id, tunnel.sequence, 0u,
                ack, sizeof(ack), &ack_length) != AVIC_KNX_OK ||
            !send_datagram(transport, &transport->data_endpoint, ack, ack_length)) return -1;
        return 0;
    }
    if (tunnel.sequence != transport->next_rx_sequence) return -1;
    if (avic_knx_cemi_decode(tunnel.cemi, tunnel.cemi_length, cemi) != AVIC_KNX_OK) {
        if (avic_knx_tunneling_ack_encode(transport->channel_id, tunnel.sequence, 0x21u,
                ack, sizeof(ack), &ack_length) == AVIC_KNX_OK)
            (void)send_datagram(transport, &transport->data_endpoint, ack, ack_length);
        return -1;
    }
    /* tunnel.cemi points into the local datagram stack buffer. Preserve TPDU
       bytes in transport-owned storage before returning the view to the caller. */
    memcpy(transport->last_rx_tpdu, cemi->tpdu, cemi->tpdu_length);
    cemi->tpdu = transport->last_rx_tpdu;
    if (avic_knx_tunneling_ack_encode(transport->channel_id, tunnel.sequence, 0u,
            ack, sizeof(ack), &ack_length) != AVIC_KNX_OK ||
        !send_datagram(transport, &transport->data_endpoint, ack, ack_length)) return -1;
    transport->next_rx_sequence++;
    transport->have_rx_sequence = 1;
    if (inet_ntop(AF_INET, &peer.sin_addr, source_ip, 16) == NULL) return -1;
    return 1;
}

void avic_knx_tunnel_close(avic_knx_tunnel_transport *transport)
{
    if (transport == NULL) return;
    if (transport->socket_fd != KNX_INVALID_SOCKET && transport->connected) {
        uint8_t request[24], response[64]; size_t request_length = 0;
        struct sockaddr_in peer;
        if (avic_knx_disconnect_request_encode(transport->local_ip, transport->local_port,
                transport->channel_id, request, sizeof(request), &request_length) == AVIC_KNX_OK &&
            send_datagram(transport, &transport->remote_endpoint, request, request_length)) {
            (void)receive_datagram(transport, response, sizeof(response), 300u, &peer);
        }
    }
    if (transport->socket_fd != KNX_INVALID_SOCKET) KNX_CLOSE_SOCKET(transport->socket_fd);
    avic_knx_tunnel_init(transport);
}
