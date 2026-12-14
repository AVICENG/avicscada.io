#include "knxnetip_codec.h"

#include <math.h>
#include <string.h>

#define KNXNETIP_VERSION 0x10u
#define KNX_SERVICE_CORE 0x0200u
#define KNX_SERVICE_DEVICE_CONFIGURATION 0x0310u
#define KNX_SERVICE_TUNNELING 0x0420u
#define KNX_SERVICE_ROUTING 0x0530u
#define KNX_CEMI_L_DATA_REQ 0x11u
#define KNX_CEMI_L_DATA_IND 0x29u
#define KNX_CEMI_L_DATA_CON 0x2Eu
#define KNX_APCI_GROUP_VALUE_READ 0x00u
#define KNX_APCI_GROUP_VALUE_RESPONSE 0x01u
#define KNX_APCI_GROUP_VALUE_WRITE 0x02u

static int service_supported(uint16_t service)
{
    return (service >= KNX_SERVICE_CORE && service <= 0x020Au) ||
           (service >= KNX_SERVICE_DEVICE_CONFIGURATION && service <= 0x0310u) ||
           (service >= KNX_SERVICE_TUNNELING && service <= 0x0421u) ||
           service == KNX_SERVICE_ROUTING || service == 0x0531u;
}

avic_knx_status avic_knxnetip_decode(const uint8_t *datagram, size_t length,
                                      avic_knxnetip_view *view)
{
    uint16_t declared;
    if (datagram == NULL || view == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (length < AVIC_KNXNETIP_HEADER_SIZE) return AVIC_KNX_TRUNCATED;
    if (datagram[0] != AVIC_KNXNETIP_HEADER_SIZE) return AVIC_KNX_BAD_HEADER_LENGTH;
    if (datagram[1] != KNXNETIP_VERSION) return AVIC_KNX_BAD_VERSION;
    declared = (uint16_t)(((uint16_t)datagram[4] << 8) | datagram[5]);
    if (declared != length || declared < AVIC_KNXNETIP_HEADER_SIZE)
        return AVIC_KNX_LENGTH_MISMATCH;
    view->service_type = (uint16_t)(((uint16_t)datagram[2] << 8) | datagram[3]);
    if (!service_supported(view->service_type)) return AVIC_KNX_UNSUPPORTED_SERVICE;
    view->body = datagram + AVIC_KNXNETIP_HEADER_SIZE;
    view->body_length = length - AVIC_KNXNETIP_HEADER_SIZE;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knxnetip_encode(uint16_t service_type,
                                      const uint8_t *body, size_t body_length,
                                      uint8_t *output, size_t capacity,
                                      size_t *written)
{
    size_t total = AVIC_KNXNETIP_HEADER_SIZE + body_length;
    if (output == NULL || written == NULL || (body == NULL && body_length != 0))
        return AVIC_KNX_INVALID_ARGUMENT;
    if (!service_supported(service_type)) return AVIC_KNX_UNSUPPORTED_SERVICE;
    if (total > UINT16_MAX || capacity < total) return AVIC_KNX_VALUE_OUT_OF_RANGE;
    output[0] = AVIC_KNXNETIP_HEADER_SIZE;
    output[1] = KNXNETIP_VERSION;
    output[2] = (uint8_t)(service_type >> 8);
    output[3] = (uint8_t)service_type;
    output[4] = (uint8_t)(total >> 8);
    output[5] = (uint8_t)total;
    if (body_length != 0) memcpy(output + AVIC_KNXNETIP_HEADER_SIZE, body, body_length);
    *written = total;
    return AVIC_KNX_OK;
}

static avic_knx_status encode_hpai(const uint8_t local_ip[4], uint16_t local_port,
                                         uint8_t output[8])
{
    if (local_ip == NULL || output == NULL || local_port == 0u)
        return AVIC_KNX_INVALID_ARGUMENT;
    output[0] = 8u; output[1] = 1u;
    memcpy(output + 2u, local_ip, 4u);
    output[6] = (uint8_t)(local_port >> 8); output[7] = (uint8_t)local_port;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_connect_request_encode(const uint8_t local_ip[4], uint16_t local_port,
                                                uint8_t *output, size_t capacity, size_t *written)
{
    uint8_t body[12];
    avic_knx_status status;
    if (output == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (capacity < 18u) return AVIC_KNX_TRUNCATED;
    status = encode_hpai(multicast_ip, local_port, body);
    if (status != AVIC_KNX_OK) return status;
    body[8] = 4u; body[9] = 4u; body[10] = 2u; body[11] = 0u;
    return avic_knxnetip_encode(0x0205u, body, sizeof(body), output, capacity, written);
}

avic_knx_status avic_knx_search_request_encode(const uint8_t multicast_ip[4], uint16_t local_port,
                                                 uint8_t *output, size_t capacity, size_t *written)
{
    uint8_t body[8];
    avic_knx_status status;
    if (output == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    status = encode_hpai(local_ip, local_port, body);
    if (status != AVIC_KNX_OK) return status;
    return avic_knxnetip_encode(0x0201u, body, sizeof(body), output, capacity, written);
}

avic_knx_status avic_knx_search_response_decode(const uint8_t *datagram, size_t length,
                                                 avic_knx_search_response *response)
{
    avic_knxnetip_view packet;
    avic_knx_status status;
    const uint8_t *body;
    size_t dib_offset;
    uint8_t dib_length;
    if (response == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    status = avic_knxnetip_decode(datagram, length, &packet);
    if (status != AVIC_KNX_OK) return status;
    if (packet.service_type != 0x0202u) return AVIC_KNX_UNSUPPORTED_SERVICE;
    /* HPAI (8 bytes) followed by the mandatory Device Information DIB. */
    if (packet.body_length < 62u) return AVIC_KNX_LENGTH_MISMATCH;
    body = packet.body;
    if (body[0] != 8u || (body[1] != 1u && body[1] != 2u))
        return AVIC_KNX_BAD_HEADER_LENGTH;
    dib_offset = 8u;
    dib_length = body[dib_offset];
    if (dib_length < 54u || body[dib_offset + 1u] != 1u ||
        packet.body_length < dib_offset + dib_length)
        return AVIC_KNX_LENGTH_MISMATCH;
    response->control_endpoint.host_protocol = body[1];
    memcpy(response->control_endpoint.address, body + 2u, 4u);
    response->control_endpoint.port = (uint16_t)(((uint16_t)body[6] << 8) | body[7]);
    response->medium = body[dib_offset + 2u];
    response->status = body[dib_offset + 3u];
    response->individual_address = (uint16_t)(((uint16_t)body[dib_offset + 4u] << 8)
        | body[dib_offset + 5u]);
    response->project_installation_id = (uint16_t)(((uint16_t)body[dib_offset + 6u] << 8)
        | body[dib_offset + 7u]);
    memcpy(response->serial_number, body + dib_offset + 8u, 6u);
    memcpy(response->routing_multicast_address, body + dib_offset + 14u, 4u);
    memcpy(response->mac_address, body + dib_offset + 18u, 6u);
    memcpy(response->friendly_name, body + dib_offset + 24u, 30u);
    response->friendly_name[30] = '\0';
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_connect_response_decode(const uint8_t *datagram, size_t length,
                                                  avic_knx_connect_response *response)
{
    avic_knxnetip_view packet;
    avic_knx_status status;
    const uint8_t *body;
    if (response == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    status = avic_knxnetip_decode(datagram, length, &packet);
    if (status != AVIC_KNX_OK) return status;
    if (packet.service_type != 0x0206u) return AVIC_KNX_UNSUPPORTED_SERVICE;
    if (packet.body_length != 14u) return AVIC_KNX_LENGTH_MISMATCH;
    body = packet.body;
    if (body[2] != 8u || body[3] != 1u || body[10] != 4u || body[11] != 4u)
        return AVIC_KNX_BAD_HEADER_LENGTH;
    response->channel_id = body[0];
    response->status = body[1];
    response->data_endpoint.host_protocol = body[3];
    memcpy(response->data_endpoint.address, body + 4u, 4u);
    response->data_endpoint.port = (uint16_t)(((uint16_t)body[8] << 8) | body[9]);
    response->connection_type = body[11];
    response->individual_address = (uint16_t)(((uint16_t)body[12] << 8) | body[13]);
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_tunneling_decode(const uint8_t *datagram, size_t length,
                                           avic_knx_tunneling_view *view)
{
    avic_knxnetip_view packet;
    avic_knx_status status;
    if (view == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    status = avic_knxnetip_decode(datagram, length, &packet);
    if (status != AVIC_KNX_OK) return status;
    if (packet.service_type != 0x0420u) return AVIC_KNX_UNSUPPORTED_SERVICE;
    if (packet.body_length < 5u || packet.body[0] != 4u || packet.body[3] != 0u)
        return AVIC_KNX_LENGTH_MISMATCH;
    view->channel_id = packet.body[1];
    view->sequence = packet.body[2];
    view->cemi = packet.body + 4u;
    view->cemi_length = packet.body_length - 4u;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_tunnel_request_encode(uint8_t channel_id, uint8_t sequence,
                                                 const uint8_t *cemi, size_t cemi_length,
                                                 uint8_t *output, size_t capacity, size_t *written)
{
    uint8_t body[AVIC_KNX_CEMI_MAX_TPDU + 11u];
    size_t total;
    if (cemi == NULL || output == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (cemi_length < 10u || cemi_length > AVIC_KNX_CEMI_MAX_TPDU + 9u)
        return AVIC_KNX_BAD_CEMI_LENGTH;
    if (cemi_length + 10u > sizeof(body) || capacity < cemi_length + 10u)
        return AVIC_KNX_TRUNCATED;
    body[0] = 4u; body[1] = channel_id; body[2] = sequence; body[3] = 0u;
    memcpy(body + 4u, cemi, cemi_length);
    avic_knx_status status = avic_knxnetip_encode(0x0420u, body, cemi_length + 4u,
        output, capacity, &total);
    if (status == AVIC_KNX_OK) *written = total;
    return status;
}

static avic_knx_status cemi_group_encode(uint8_t message_code, uint16_t source_address,
                                         uint16_t group_address, const uint8_t *tpdu,
                                         size_t tpdu_length, uint8_t *output,
                                         size_t capacity, size_t *written)
{
    size_t total = 9u + tpdu_length;
    if (tpdu == NULL || output == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (tpdu_length < 2u || tpdu_length > AVIC_KNX_CEMI_MAX_TPDU)
        return AVIC_KNX_BAD_TPDU;
    if (capacity < total) return AVIC_KNX_TRUNCATED;
    output[0] = message_code;
    output[1] = 0u;
    output[2] = 0xBCu;
    output[3] = 0xE0u;
    output[4] = (uint8_t)(source_address >> 8);
    output[5] = (uint8_t)source_address;
    output[6] = (uint8_t)(group_address >> 8);
    output[7] = (uint8_t)group_address;
    output[8] = (uint8_t)(tpdu_length - 1u);
    memcpy(output + 9u, tpdu, tpdu_length);
    *written = total;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_cemi_group_read_encode(uint16_t source_address, uint16_t group_address,
                                                 uint8_t *output, size_t capacity, size_t *written)
{
    const uint8_t tpdu[2] = {0x00u, 0x00u};
    return cemi_group_encode(0x11u, source_address, group_address, tpdu, sizeof(tpdu),
                             output, capacity, written);
}

avic_knx_status avic_knx_cemi_group_write_encode(uint16_t source_address, uint16_t group_address,
                                                  const uint8_t *tpdu, size_t tpdu_length,
                                                  uint8_t *output, size_t capacity, size_t *written)
{
    if (tpdu == NULL || tpdu_length < 2u ||
        (((uint16_t)(tpdu[0] & 0x03u) << 2) | (tpdu[1] >> 6)) != KNX_APCI_GROUP_VALUE_WRITE)
        return AVIC_KNX_BAD_TPDU;
    return cemi_group_encode(0x11u, source_address, group_address, tpdu, tpdu_length,
                             output, capacity, written);
}

avic_knx_status avic_knx_tunneling_ack_decode(const uint8_t *datagram, size_t length,
                                                avic_knx_tunneling_ack *ack)
{
    avic_knxnetip_view packet;
    avic_knx_status status;
    if (ack == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    status = avic_knxnetip_decode(datagram, length, &packet);
    if (status != AVIC_KNX_OK) return status;
    if (packet.service_type != 0x0421u) return AVIC_KNX_UNSUPPORTED_SERVICE;
    if (packet.body_length != 4u || packet.body[0] != 4u) return AVIC_KNX_LENGTH_MISMATCH;
    ack->channel_id = packet.body[1];
    ack->sequence = packet.body[2];
    ack->status = packet.body[3];
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_tunneling_ack_encode(uint8_t channel_id, uint8_t sequence,
                                               uint8_t status, uint8_t *output,
                                               size_t capacity, size_t *written)
{
    uint8_t body[4] = {4u, channel_id, sequence, status};
    return avic_knxnetip_encode(0x0421u, body, sizeof(body), output, capacity, written);
}

avic_knx_status avic_knx_connection_state_request_encode(const uint8_t local_ip[4],
                                                           uint16_t local_port, uint8_t channel_id,
                                                           uint8_t *output, size_t capacity,
                                                           size_t *written)
{
    uint8_t body[10];
    avic_knx_status status;
    if (output == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (capacity < 16u) return AVIC_KNX_TRUNCATED;
    status = encode_hpai(local_ip, local_port, body);
    if (status != AVIC_KNX_OK) return status;
    memmove(body + 2u, body, 8u);
    body[0] = channel_id; body[1] = 0u;
    return avic_knxnetip_encode(0x0207u, body, sizeof(body), output, capacity, written);
}

avic_knx_status avic_knx_disconnect_request_encode(const uint8_t local_ip[4],
                                                    uint16_t local_port, uint8_t channel_id,
                                                    uint8_t *output, size_t capacity,
                                                    size_t *written)
{
    uint8_t body[10];
    avic_knx_status status;
    if (output == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (capacity < 16u) return AVIC_KNX_TRUNCATED;
    status = encode_hpai(local_ip, local_port, body);
    if (status != AVIC_KNX_OK) return status;
    memmove(body + 2u, body, 8u);
    body[0] = channel_id; body[1] = 0u;
    return avic_knxnetip_encode(0x0209u, body, sizeof(body), output, capacity, written);
}

avic_knx_status avic_knx_cemi_decode(const uint8_t *cemi, size_t length,
                                      avic_knx_cemi_view *view)
{
    size_t offset, tpdu_length;
    if (cemi == NULL || view == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (length < 10u) return AVIC_KNX_TRUNCATED;
    if (cemi[0] != KNX_CEMI_L_DATA_REQ && cemi[0] != KNX_CEMI_L_DATA_IND &&
        cemi[0] != KNX_CEMI_L_DATA_CON) return AVIC_KNX_BAD_CEMI_MESSAGE;
    offset = 2u + cemi[1];
    if (offset > length || length - offset < 7u) return AVIC_KNX_BAD_CEMI_LENGTH;
    tpdu_length = (size_t)cemi[offset + 6u] + 1u;
    if (tpdu_length == 0u || tpdu_length > AVIC_KNX_CEMI_MAX_TPDU ||
        length - (offset + 7u) != tpdu_length) return AVIC_KNX_BAD_CEMI_LENGTH;
    view->message_code = cemi[0];
    view->control_1 = cemi[offset];
    view->control_2 = cemi[offset + 1u];
    view->source_address = (uint16_t)(((uint16_t)cemi[offset + 2u] << 8) | cemi[offset + 3u]);
    view->destination_address = (uint16_t)(((uint16_t)cemi[offset + 4u] << 8) | cemi[offset + 5u]);
    view->destination_is_group = (uint8_t)((view->control_2 & 0x80u) != 0u);
    view->hop_count = (uint8_t)((view->control_2 >> 4) & 0x07u);
    view->tpdu = cemi + offset + 7u;
    view->tpdu_length = tpdu_length;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_group_address_parse(uint16_t raw,
                                              avic_knx_group_address *address)
{
    if (address == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    address->main = (uint16_t)((raw >> 11) & 0x1Fu);
    address->middle = (uint8_t)((raw >> 8) & 0x07u);
    address->sub = (uint8_t)(raw & 0xFFu);
    return AVIC_KNX_OK;
}

uint16_t avic_knx_group_address_pack(uint16_t main, uint8_t middle, uint8_t sub)
{
    if (main > 31u || middle > 7u) return UINT16_MAX;
    return (uint16_t)((main << 11) | ((uint16_t)middle << 8) | sub);
}

static avic_knx_status apci_check(const uint8_t *tpdu, size_t length, uint16_t expected)
{
    uint16_t apci;
    if (tpdu == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (length < 2u) return AVIC_KNX_BAD_TPDU;
    apci = (uint16_t)(((uint16_t)(tpdu[0] & 0x03u) << 2) | (tpdu[1] >> 6));
    if (apci != expected) return AVIC_KNX_BAD_TPDU;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_apci_decode(const uint8_t *tpdu, size_t length, uint16_t *apci)
{
    if (tpdu == NULL || apci == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (length < 2u) return AVIC_KNX_BAD_TPDU;
    *apci = (uint16_t)(((uint16_t)(tpdu[0] & 0x03u) << 2) | (tpdu[1] >> 6));
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt1_decode(const uint8_t *tpdu, size_t length, uint8_t *value)
{
    avic_knx_status s;
    if (value == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (length != 2u) return AVIC_KNX_BAD_TPDU;
    s = apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_RESPONSE);
    if (s != AVIC_KNX_OK && apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_WRITE) != AVIC_KNX_OK)
        return AVIC_KNX_BAD_TPDU;
    *value = (uint8_t)(tpdu[1] & 0x01u);
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt1_encode(uint8_t value, uint8_t *tpdu, size_t capacity, size_t *written)
{
    if (tpdu == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (value > 1u) return AVIC_KNX_VALUE_OUT_OF_RANGE;
    if (capacity < 2u) return AVIC_KNX_TRUNCATED;
    tpdu[0] = 0x00u;
    tpdu[1] = (uint8_t)(0x80u | value);
    *written = 2u;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt5_decode(const uint8_t *tpdu, size_t length, uint8_t *value)
{
    if (value == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_RESPONSE) != AVIC_KNX_OK &&
        apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_WRITE) != AVIC_KNX_OK)
        return AVIC_KNX_BAD_TPDU;
    if (length != 3u) return AVIC_KNX_BAD_TPDU;
    *value = tpdu[2];
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt5_encode(uint8_t value, uint8_t *tpdu, size_t capacity, size_t *written)
{
    if (tpdu == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (capacity < 3u) return AVIC_KNX_TRUNCATED;
    tpdu[0] = 0x00u; tpdu[1] = 0x80u; tpdu[2] = value; *written = 3u;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt5_001_decode(const uint8_t *tpdu, size_t length, float *percentage)
{
    uint8_t raw = 0u;
    avic_knx_status status;
    if (percentage == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    status = avic_knx_dpt5_decode(tpdu, length, &raw);
    if (status != AVIC_KNX_OK) return status;
    *percentage = ((float)raw * 100.0f) / 255.0f;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt5_001_encode(float percentage, uint8_t *tpdu, size_t capacity, size_t *written)
{
    long raw;
    if (tpdu == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (!isfinite(percentage) || percentage < 0.0f || percentage > 100.0f)
        return AVIC_KNX_VALUE_OUT_OF_RANGE;
    raw = lroundf(percentage * 255.0f / 100.0f);
    return avic_knx_dpt5_encode((uint8_t)raw, tpdu, capacity, written);
}

avic_knx_status avic_knx_dpt9_decode(const uint8_t *tpdu, size_t length, float *value)
{
    uint16_t raw; int sign, exponent, mantissa; float result;
    if (value == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_RESPONSE) != AVIC_KNX_OK &&
        apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_WRITE) != AVIC_KNX_OK)
        return AVIC_KNX_BAD_TPDU;
    if (length != 4u) return AVIC_KNX_BAD_TPDU;
    raw = (uint16_t)(((uint16_t)tpdu[2] << 8) | tpdu[3]);
    sign = (raw & 0x8000u) ? -1 : 1;
    exponent = (raw >> 11) & 0x0Fu;
    mantissa = raw & 0x07FFu;
    result = (float)(sign * (int)(mantissa * (1 << exponent))) / 100.0f;
    if (!isfinite(result)) return AVIC_KNX_VALUE_OUT_OF_RANGE;
    *value = result;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt9_encode(float value, uint8_t *tpdu, size_t capacity, size_t *written)
{
    int mantissa, exponent = 0, sign = 0;
    long scaled; uint16_t raw;
    if (tpdu == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (capacity < 4u) return AVIC_KNX_TRUNCATED;
    if (!isfinite(value) || value < -671088.64f || value > 670760.96f)
        return AVIC_KNX_VALUE_OUT_OF_RANGE;
    scaled = lroundf(value * 100.0f);
    if (scaled < 0) { sign = 1; scaled = -scaled; }
    while (scaled > 2047 && exponent < 15) { scaled >>= 1; exponent++; }
    if (scaled > 2047) return AVIC_KNX_VALUE_OUT_OF_RANGE;
    mantissa = (int)scaled;
    raw = (uint16_t)((sign << 15) | (exponent << 11) | (mantissa & 0x07FF));
    tpdu[0] = 0x00u; tpdu[1] = 0x80u;
    tpdu[2] = (uint8_t)(raw >> 8); tpdu[3] = (uint8_t)raw;
    *written = 4u;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt14_decode(const uint8_t *tpdu, size_t length, float *value)
{
    uint32_t bits; float decoded;
    if (value == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_RESPONSE) != AVIC_KNX_OK &&
        apci_check(tpdu, length, KNX_APCI_GROUP_VALUE_WRITE) != AVIC_KNX_OK)
        return AVIC_KNX_BAD_TPDU;
    if (length != 6u) return AVIC_KNX_BAD_TPDU;
    bits = ((uint32_t)tpdu[2] << 24) | ((uint32_t)tpdu[3] << 16) |
           ((uint32_t)tpdu[4] << 8) | tpdu[5];
    memcpy(&decoded, &bits, sizeof(decoded));
    if (!isfinite(decoded)) return AVIC_KNX_VALUE_OUT_OF_RANGE;
    *value = decoded;
    return AVIC_KNX_OK;
}

avic_knx_status avic_knx_dpt14_encode(float value, uint8_t *tpdu, size_t capacity, size_t *written)
{
    uint32_t bits;
    if (tpdu == NULL || written == NULL) return AVIC_KNX_INVALID_ARGUMENT;
    if (capacity < 6u) return AVIC_KNX_TRUNCATED;
    if (!isfinite(value)) return AVIC_KNX_VALUE_OUT_OF_RANGE;
    memcpy(&bits, &value, sizeof(bits));
    tpdu[0] = 0x00u; tpdu[1] = 0x80u;
    tpdu[2] = (uint8_t)(bits >> 24); tpdu[3] = (uint8_t)(bits >> 16);
    tpdu[4] = (uint8_t)(bits >> 8); tpdu[5] = (uint8_t)bits;
    *written = 6u;
    return AVIC_KNX_OK;
}

const char *avic_knx_status_string(avic_knx_status status)
{
    static const char *const names[] = {
        "ok", "invalid_argument", "truncated", "bad_header_length", "bad_version",
        "length_mismatch", "unsupported_service", "bad_cemi_message", "bad_cemi_length",
        "bad_group_address", "bad_tpdu", "unsupported_dpt", "value_out_of_range"
    };
    size_t n = (size_t)status;
    return n < sizeof(names) / sizeof(names[0]) ? names[n] : "unknown";
}
