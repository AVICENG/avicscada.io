#include "mstp_frame.h"

#include <stdio.h>
#include <string.h>

static unsigned checks;

static uint8_t test_header_crc(const uint8_t *bytes, size_t length)
{
    uint8_t crc = 0xFFu;
    for (size_t index = 0; index < length; ++index) {
        crc ^= bytes[index];
        for (unsigned bit = 0; bit < 8u; ++bit) {
            crc = (crc & 1u) != 0u
                ? (uint8_t)((crc >> 1u) ^ 0x81u)
                : (uint8_t)(crc >> 1u);
        }
    }
    return (uint8_t)~crc;
}

static int expect_status(const char *name, avic_mstp_frame_status actual,
                         avic_mstp_frame_status expected)
{
    ++checks;
    if (actual != expected) {
        fprintf(stderr, "%s: expected %s, got %s\n", name,
                avic_mstp_frame_status_string(expected),
                avic_mstp_frame_status_string(actual));
        return 0;
    }
    return 1;
}

int main(void)
{
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    uint8_t decoded_data[AVIC_MSTP_MAX_DATA_LENGTH];
    size_t wire_length = 0u;
    avic_mstp_frame decoded;
    const uint8_t apdu[] = {0x01u, 0x20u, 0xFFu, 0x00u, 0x5Au};
    avic_mstp_frame frame = {
        AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY, 0xFFu, 10u,
        (uint16_t)sizeof(apdu), apdu
    };

    if (!expect_status("encode_data_frame",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    if (!expect_status("decode_data_frame",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_OK)) return 1;
    ++checks;
    if (decoded.type != frame.type || decoded.destination != frame.destination ||
        decoded.source != frame.source || decoded.data_length != (uint16_t)sizeof(apdu) ||
        memcmp(decoded.data, apdu, sizeof(apdu)) != 0) {
        fprintf(stderr, "round_trip_data_frame: decoded fields differ\n");
        return 1;
    }

    frame.type = AVIC_MSTP_FRAME_TOKEN;
    frame.destination = 20u;
    frame.data = NULL;
    frame.data_length = 0u;
    if (!expect_status("encode_token",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    if (!expect_status("decode_token",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_OK)) return 1;
    ++checks;
    if (decoded.type != AVIC_MSTP_FRAME_TOKEN || decoded.data_length != 0u ||
        decoded.data != NULL) {
        fprintf(stderr, "token_round_trip: invalid decoded token\n");
        return 1;
    }

    frame.destination = 0xFFu;
    if (!expect_status("reject_broadcast_token_encode",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_INVALID_DESTINATION)) return 1;
    frame.destination = 20u;
    if (!expect_status("encode_token_for_broadcast_decode",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    wire[3] = 0xFFu;
    wire[7] = test_header_crc(wire + 2u, 5u);
    if (!expect_status("reject_broadcast_token_decode",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_INVALID_DESTINATION)) return 1;

    frame.type = AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY;
    frame.data = apdu;
    frame.data_length = (uint16_t)sizeof(apdu);
    if (!expect_status("bad_header_crc",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    wire[2] ^= 0x01u;
    if (!expect_status("reject_bad_header_crc",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_BAD_HEADER_CRC)) return 1;

    if (!expect_status("encode_for_data_crc",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    wire[AVIC_MSTP_HEADER_LENGTH] ^= 0x80u;
    if (!expect_status("reject_bad_data_crc",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_BAD_DATA_CRC)) return 1;

    if (!expect_status("encode_for_truncation",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    if (!expect_status("reject_truncated",
            avic_mstp_frame_decode(wire, wire_length - 1u, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_TRUNCATED)) return 1;
    wire[0] = 0u;
    if (!expect_status("reject_bad_preamble",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_BAD_PREAMBLE)) return 1;

    if (!expect_status("encode_for_reserved_address_decode",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    wire[3] = 254u;
    wire[7] = test_header_crc(wire + 2u, 5u);
    if (!expect_status("decode_accepts_slave_destination_254",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_OK)) return 1;
    wire[3] = 10u;
    wire[4] = 128u;
    wire[7] = test_header_crc(wire + 2u, 5u);
    if (!expect_status("decode_accepts_slave_source_128",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_OK)) return 1;
    wire[4] = 0xFFu;
    wire[7] = test_header_crc(wire + 2u, 5u);
    if (!expect_status("decode_rejects_broadcast_source",
            avic_mstp_frame_decode(wire, wire_length, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_INVALID_SOURCE)) return 1;

    frame.type = (avic_mstp_frame_type)99;
    if (!expect_status("reject_unknown_type",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_INVALID_TYPE)) return 1;
    frame.type = AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY;
    frame.source = 0xFFu;
    if (!expect_status("reject_broadcast_source",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_INVALID_SOURCE)) return 1;
    frame.source = 128u;
    frame.destination = 254u;
    if (!expect_status("encode_slave_to_slave_unicast",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    frame.source = 0xFFu;
    if (!expect_status("reject_broadcast_source_address",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_INVALID_SOURCE)) return 1;
    frame.source = 10u;
    frame.destination = 0xFFu;
    frame.type = AVIC_MSTP_FRAME_TOKEN;
    if (!expect_status("reject_token_broadcast_destination",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_INVALID_DESTINATION)) return 1;
    frame.type = AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY;
    frame.data_length = 0u;
    frame.data = NULL;
    if (!expect_status("reject_empty_data_frame",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_INVALID_LENGTH)) return 1;
    frame.data_length = (uint16_t)(AVIC_MSTP_MAX_DATA_LENGTH + 1u);
    frame.data = apdu;
    if (!expect_status("reject_oversized_data",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_INVALID_LENGTH)) return 1;
    frame.data_length = (uint16_t)sizeof(apdu);
    if (!expect_status("encode_for_buffer_limits",
            avic_mstp_frame_encode(&frame, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_OK)) return 1;
    const size_t valid_wire_length = wire_length;
    if (!expect_status("reject_small_output",
            avic_mstp_frame_encode(&frame, wire, 8u, &wire_length),
            AVIC_MSTP_FRAME_BUFFER_TOO_SMALL)) return 1;
    if (!expect_status("reject_small_decode_storage",
            avic_mstp_frame_decode(wire, valid_wire_length, &decoded,
                                   decoded_data, 1u),
            AVIC_MSTP_FRAME_BUFFER_TOO_SMALL)) return 1;
    wire[valid_wire_length] = 0xFFu;
    if (!expect_status("accept_single_ff_padding",
            avic_mstp_frame_decode(wire, valid_wire_length + 1u, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_OK)) return 1;
    wire[valid_wire_length] = 0x00u;
    if (!expect_status("reject_non_ff_trailing_byte",
            avic_mstp_frame_decode(wire, valid_wire_length + 1u, &decoded,
                                   decoded_data, sizeof(decoded_data)),
            AVIC_MSTP_FRAME_INVALID_LENGTH)) return 1;
    if (!expect_status("reject_null_frame",
            avic_mstp_frame_encode(NULL, wire, sizeof(wire), &wire_length),
            AVIC_MSTP_FRAME_NULL_ARGUMENT)) return 1;

    printf("bacnet_mstp_frame_tests=passed checks=%u\n", checks);
    return 0;
}
