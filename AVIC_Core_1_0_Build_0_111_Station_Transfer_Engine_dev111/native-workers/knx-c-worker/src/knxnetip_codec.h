#ifndef AVIC_KNXNETIP_CODEC_H
#define AVIC_KNXNETIP_CODEC_H

#include <stddef.h>
#include <stdint.h>

#define AVIC_KNXNETIP_HEADER_SIZE 6u
#define AVIC_KNXNETIP_MAX_DATAGRAM 65535u
#define AVIC_KNX_CEMI_MAX_TPDU 255u

typedef enum {
    AVIC_KNX_OK = 0,
    AVIC_KNX_INVALID_ARGUMENT,
    AVIC_KNX_TRUNCATED,
    AVIC_KNX_BAD_HEADER_LENGTH,
    AVIC_KNX_BAD_VERSION,
    AVIC_KNX_LENGTH_MISMATCH,
    AVIC_KNX_UNSUPPORTED_SERVICE,
    AVIC_KNX_BAD_CEMI_MESSAGE,
    AVIC_KNX_BAD_CEMI_LENGTH,
    AVIC_KNX_BAD_GROUP_ADDRESS,
    AVIC_KNX_BAD_TPDU,
    AVIC_KNX_UNSUPPORTED_DPT,
    AVIC_KNX_VALUE_OUT_OF_RANGE
} avic_knx_status;

typedef struct {
    uint16_t service_type;
    const uint8_t *body;
    size_t body_length;
} avic_knxnetip_view;

typedef struct {
    uint8_t host_protocol;
    uint8_t address[4];
    uint16_t port;
} avic_knx_hpai;

typedef struct {
    uint8_t channel_id;
    uint8_t status;
    avic_knx_hpai data_endpoint;
    uint8_t connection_type;
    uint16_t individual_address;
} avic_knx_connect_response;

/* KNXnet/IP Core Search Response fields used by Niagara's Learn table. */
typedef struct {
    avic_knx_hpai control_endpoint;
    uint8_t medium;
    uint8_t status;
    uint16_t individual_address;
    uint16_t project_installation_id;
    uint8_t serial_number[6];
    uint8_t routing_multicast_address[4];
    uint8_t mac_address[6];
    char friendly_name[31];
} avic_knx_search_response;

typedef struct {
    uint8_t channel_id;
    uint8_t sequence;
    uint8_t status;
} avic_knx_tunneling_ack;

typedef struct {
    uint8_t channel_id;
    uint8_t sequence;
    const uint8_t *cemi;
    size_t cemi_length;
} avic_knx_tunneling_view;

typedef struct {
    uint8_t message_code;
    uint8_t control_1;
    uint8_t control_2;
    uint16_t source_address;
    uint16_t destination_address;
    uint8_t destination_is_group;
    uint8_t hop_count;
    const uint8_t *tpdu;
    size_t tpdu_length;
} avic_knx_cemi_view;

typedef struct {
    uint16_t main;
    uint8_t middle;
    uint8_t sub;
} avic_knx_group_address;

avic_knx_status avic_knxnetip_decode(const uint8_t *datagram, size_t length,
                                      avic_knxnetip_view *view);
avic_knx_status avic_knxnetip_encode(uint16_t service_type,
                                      const uint8_t *body, size_t body_length,
                                      uint8_t *output, size_t capacity,
                                      size_t *written);
avic_knx_status avic_knx_connect_request_encode(const uint8_t local_ip[4], uint16_t local_port,
                                                uint8_t *output, size_t capacity, size_t *written);
avic_knx_status avic_knx_search_request_encode(const uint8_t multicast_ip[4], uint16_t local_port,
                                                 uint8_t *output, size_t capacity, size_t *written);
avic_knx_status avic_knx_search_response_decode(const uint8_t *datagram, size_t length,
                                                 avic_knx_search_response *response);
avic_knx_status avic_knx_connect_response_decode(const uint8_t *datagram, size_t length,
                                                  avic_knx_connect_response *response);
avic_knx_status avic_knx_tunneling_decode(const uint8_t *datagram, size_t length,
                                           avic_knx_tunneling_view *view);
avic_knx_status avic_knx_tunnel_request_encode(uint8_t channel_id, uint8_t sequence,
                                                 const uint8_t *cemi, size_t cemi_length,
                                                 uint8_t *output, size_t capacity, size_t *written);
avic_knx_status avic_knx_cemi_group_read_encode(uint16_t source_address, uint16_t group_address,
                                                 uint8_t *output, size_t capacity, size_t *written);
avic_knx_status avic_knx_cemi_group_write_encode(uint16_t source_address, uint16_t group_address,
                                                  const uint8_t *tpdu, size_t tpdu_length,
                                                  uint8_t *output, size_t capacity, size_t *written);
avic_knx_status avic_knx_tunneling_ack_decode(const uint8_t *datagram, size_t length,
                                                avic_knx_tunneling_ack *ack);
avic_knx_status avic_knx_tunneling_ack_encode(uint8_t channel_id, uint8_t sequence,
                                               uint8_t status, uint8_t *output,
                                               size_t capacity, size_t *written);
avic_knx_status avic_knx_connection_state_request_encode(const uint8_t local_ip[4],
                                                           uint16_t local_port, uint8_t channel_id,
                                                           uint8_t *output, size_t capacity,
                                                           size_t *written);
avic_knx_status avic_knx_disconnect_request_encode(const uint8_t local_ip[4],
                                                    uint16_t local_port, uint8_t channel_id,
                                                    uint8_t *output, size_t capacity,
                                                    size_t *written);
avic_knx_status avic_knx_cemi_decode(const uint8_t *cemi, size_t length,
                                      avic_knx_cemi_view *view);
avic_knx_status avic_knx_group_address_parse(uint16_t raw,
                                              avic_knx_group_address *address);
uint16_t avic_knx_group_address_pack(uint16_t main, uint8_t middle, uint8_t sub);
avic_knx_status avic_knx_apci_decode(const uint8_t *tpdu, size_t length, uint16_t *apci);
avic_knx_status avic_knx_dpt1_decode(const uint8_t *tpdu, size_t length, uint8_t *value);
avic_knx_status avic_knx_dpt1_encode(uint8_t value, uint8_t *tpdu, size_t capacity, size_t *written);
avic_knx_status avic_knx_dpt5_decode(const uint8_t *tpdu, size_t length, uint8_t *value);
avic_knx_status avic_knx_dpt5_001_decode(const uint8_t *tpdu, size_t length, float *percentage);
avic_knx_status avic_knx_dpt5_001_encode(float percentage, uint8_t *tpdu, size_t capacity, size_t *written);
avic_knx_status avic_knx_dpt5_encode(uint8_t value, uint8_t *tpdu, size_t capacity, size_t *written);
avic_knx_status avic_knx_dpt9_decode(const uint8_t *tpdu, size_t length, float *value);
avic_knx_status avic_knx_dpt9_encode(float value, uint8_t *tpdu, size_t capacity, size_t *written);
avic_knx_status avic_knx_dpt14_decode(const uint8_t *tpdu, size_t length, float *value);
avic_knx_status avic_knx_dpt14_encode(float value, uint8_t *tpdu, size_t capacity, size_t *written);
const char *avic_knx_status_string(avic_knx_status status);

#endif
