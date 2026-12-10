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

typedef enum {
    AVIC_KNX_SEND_ACKED = 0,
    AVIC_KNX_SEND_NOT_CONNECTED,
    AVIC_KNX_SEND_INVALID_FRAME,
    AVIC_KNX_SEND_IO_ERROR,
    AVIC_KNX_SEND_PROTOCOL_NACK,
    AVIC_KNX_SEND_TIMEOUT_UNCERTAIN
} avic_knx_tunnel_send_result;

typedef struct {
    avic_knx_socket_t socket_fd;
    struct sockaddr_in remote_endpoint;
    struct sockaddr_in data_endpoint;
    uint8_t local_ip[4];
    uint16_t local_port;
    uint8_t channel_id;
    uint16_t individual_address;
    uint8_t next_tx_sequence;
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
    /* cemi.tpdu returned by poll must outlive the function's receive buffer. */
    uint8_t last_rx_tpdu[AVIC_KNX_CEMI_MAX_TPDU];
} avic_knx_tunnel_transport;

void avic_knx_tunnel_init(avic_knx_tunnel_transport *transport);
int avic_knx_tunnel_open(avic_knx_tunnel_transport *transport,
                         const char *remote_ipv4, uint16_t remote_port,
                         unsigned timeout_ms);
avic_knx_tunnel_send_result avic_knx_tunnel_send_cemi(avic_knx_tunnel_transport *transport,
                                                        const uint8_t *cemi, size_t cemi_length,
                                                        unsigned timeout_ms);
int avic_knx_tunnel_keepalive(avic_knx_tunnel_transport *transport, unsigned timeout_ms);
int avic_knx_tunnel_poll(avic_knx_tunnel_transport *transport,
                         unsigned timeout_ms, avic_knx_cemi_view *cemi,
                         char source_ip[16], int *duplicate);
void avic_knx_tunnel_close(avic_knx_tunnel_transport *transport);

#endif
