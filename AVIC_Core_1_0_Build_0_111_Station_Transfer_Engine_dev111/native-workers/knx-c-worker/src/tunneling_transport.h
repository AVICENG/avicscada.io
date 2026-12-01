#ifndef AVIC_KNX_TUNNEL_TRANSPORT_H
#define AVIC_KNX_TUNNEL_TRANSPORT_H

#include <stdint.h>

#define AVIC_KNX_PENDING_CAPACITY 8u
#define AVIC_KNX_PENDING_MAX_DATAGRAM 2048u
#include "knxnetip_codec.h"

#ifdef _WIN32
#include <winsock2.h>
typedef SOCKET avic_knx_socket_t;
#else
#include <netinet/in.h>
typedef int avic_knx_socket_t;
#endif

typedef struct {
    avic_knx_socket_t socket_fd;
    struct sockaddr_in remote_endpoint;
    struct sockaddr_in data_endpoint;
    uint8_t local_ip[4];
    uint16_t local_port;
    uint8_t channel_id;
    uint8_t next_rx_sequence;
    int have_rx_sequence;
    int connected;
    uint64_t last_keepalive_ms;
    uint8_t pending_datagrams[AVIC_KNX_PENDING_CAPACITY][AVIC_KNX_PENDING_MAX_DATAGRAM];
    size_t pending_lengths[AVIC_KNX_PENDING_CAPACITY];
    struct sockaddr_in pending_peers[AVIC_KNX_PENDING_CAPACITY];
    unsigned pending_read_index;
    unsigned pending_write_index;
    unsigned pending_count;
} avic_knx_tunnel_transport;

void avic_knx_tunnel_init(avic_knx_tunnel_transport *transport);
int avic_knx_tunnel_open(avic_knx_tunnel_transport *transport,
                         const char *remote_ipv4, uint16_t remote_port,
                         unsigned timeout_ms);
int avic_knx_tunnel_keepalive(avic_knx_tunnel_transport *transport, unsigned timeout_ms);
int avic_knx_tunnel_poll(avic_knx_tunnel_transport *transport,
                         unsigned timeout_ms, avic_knx_cemi_view *cemi,
                         char source_ip[16], int *duplicate);
void avic_knx_tunnel_close(avic_knx_tunnel_transport *transport);

#endif
