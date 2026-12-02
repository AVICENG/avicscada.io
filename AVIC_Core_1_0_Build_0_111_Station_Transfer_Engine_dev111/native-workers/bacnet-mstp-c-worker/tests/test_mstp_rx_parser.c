#include "mstp_rx_parser.h"

#include <stdio.h>
#include <string.h>

typedef struct capture {
    unsigned count;
    avic_mstp_frame_type last_type;
    uint8_t last_source;
    uint8_t last_destination;
    uint16_t last_length;
    uint8_t last_data[AVIC_MSTP_MAX_DATA_LENGTH];
} capture;

static void on_frame(const avic_mstp_frame *frame, void *context)
{
    capture *result = (capture *)context;
    ++result->count;
    result->last_type = frame->type;
    result->last_source = frame->source;
    result->last_destination = frame->destination;
    result->last_length = frame->data_length;
    if (frame->data_length > 0u)
        memcpy(result->last_data, frame->data, frame->data_length);
}

static int check(const char *name, int condition)
{
    if (!condition) {
        fprintf(stderr, "%s: failed\n", name);
        return 0;
    }
    return 1;
}

static size_t encode_data(uint8_t *wire, const uint8_t *data, uint16_t length)
{
    avic_mstp_frame frame = {
        AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY, 0xFFu, 7u, length, data
    };
    size_t wire_length = 0u;
    if (avic_mstp_frame_encode(&frame, wire, AVIC_MSTP_MAX_FRAME_LENGTH,
                               &wire_length) != AVIC_MSTP_FRAME_OK) return 0u;
    return wire_length;
}

int main(void)
{
    avic_mstp_rx_parser parser;
    capture result;
    uint8_t wire[AVIC_MSTP_MAX_FRAME_LENGTH];
    const uint8_t payload[] = {0x01u, 0x20u, 0xFFu, 0x00u, 0x7Au};
    size_t length = encode_data(wire, payload, (uint16_t)sizeof(payload));
    if (!check("encode_fixture", length > 0u)) return 1;

    memset(&result, 0, sizeof(result));
    avic_mstp_rx_parser_init(&parser);
    for (size_t i = 0; i < length; ++i) {
        if (!check("bytewise_feed_returns_one_on_final_octet",
                avic_mstp_rx_parser_feed(&parser, &wire[i], 1u,
                                         on_frame, &result) ==
                    (i + 1u == length ? 1u : 0u))) return 1;
    }
    if (!check("bytewise_frame_delivered", result.count == 1u &&
            result.last_type == AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY &&
            result.last_source == 7u && result.last_destination == 0xFFu &&
            result.last_length == (uint16_t)sizeof(payload) &&
            memcmp(result.last_data, payload, sizeof(payload)) == 0)) return 1;

    uint8_t stream[AVIC_MSTP_MAX_FRAME_LENGTH * 2u + 4u];
    stream[0] = 0x00u; stream[1] = 0x55u; stream[2] = 0x00u; stream[3] = 0xAAu;
    memcpy(stream + 4u, wire, length);
    memcpy(stream + 4u + length, wire, length);
    memset(&result, 0, sizeof(result));
    avic_mstp_rx_parser_init(&parser);
    if (!check("multiple_frames_and_noise",
            avic_mstp_rx_parser_feed(&parser, stream, 4u + 2u * length,
                                     on_frame, &result) == 2u &&
            result.count == 2u && parser.discarded_bytes >= 4u)) return 1;

    uint8_t damaged[AVIC_MSTP_MAX_FRAME_LENGTH * 2u];
    memcpy(damaged, wire, length);
    damaged[7] ^= 0x01u;
    memcpy(damaged + length, wire, length);
    memset(&result, 0, sizeof(result));
    avic_mstp_rx_parser_init(&parser);
    if (!check("bad_header_crc_resynchronizes",
            avic_mstp_rx_parser_feed(&parser, damaged, 2u * length,
                                     on_frame, &result) == 1u &&
            result.count == 1u && parser.bad_header_crc == 1u)) return 1;

    memcpy(damaged, wire, length);
    damaged[AVIC_MSTP_HEADER_LENGTH] ^= 0x80u;
    memcpy(damaged + length, wire, length);
    memset(&result, 0, sizeof(result));
    avic_mstp_rx_parser_init(&parser);
    if (!check("bad_data_crc_resynchronizes",
            avic_mstp_rx_parser_feed(&parser, damaged, 2u * length,
                                     on_frame, &result) == 1u &&
            result.count == 1u && parser.bad_data_crc == 1u)) return 1;

    memset(&result, 0, sizeof(result));
    avic_mstp_rx_parser_init(&parser);
    if (!check("truncated_first_chunk",
            avic_mstp_rx_parser_feed(&parser, wire, 4u, on_frame, &result) == 0u &&
            parser.bytes_used == 4u)) return 1;
    if (!check("truncated_second_chunk_completes",
            avic_mstp_rx_parser_feed(&parser, wire + 4u, length - 4u,
                                     on_frame, &result) == 1u &&
            result.count == 1u)) return 1;

    uint8_t maximum_payload[AVIC_MSTP_MAX_DATA_LENGTH];
    for (size_t i = 0; i < sizeof(maximum_payload); ++i)
        maximum_payload[i] = (uint8_t)(i & 0xFFu);
    length = encode_data(wire, maximum_payload, (uint16_t)sizeof(maximum_payload));
    memset(&result, 0, sizeof(result));
    avic_mstp_rx_parser_init(&parser);
    if (!check("maximum_bounded_frame",
            length == AVIC_MSTP_HEADER_LENGTH + AVIC_MSTP_MAX_DATA_LENGTH + 2u &&
            avic_mstp_rx_parser_feed(&parser, wire, length, on_frame, &result) == 1u &&
            result.last_length == AVIC_MSTP_MAX_DATA_LENGTH &&
            memcmp(result.last_data, maximum_payload, sizeof(maximum_payload)) == 0)) return 1;

    /* Inter-octet timeout aborts only the incomplete candidate. */
    length = encode_data(wire, payload, (uint16_t)sizeof(payload));
    memset(&result, 0, sizeof(result));
    avic_mstp_rx_parser_init(&parser);
    if (!check("partial_frame_before_inter_octet_timeout",
            avic_mstp_rx_parser_feed(&parser, wire, 5u, on_frame, &result) == 0u &&
            parser.bytes_used == 5u)) return 1;
    avic_mstp_rx_parser_abort_partial(&parser);
    if (!check("inter_octet_timeout_discards_partial",
            parser.bytes_used == 0u &&
            parser.state == AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST &&
            parser.malformed_frames == 1u)) return 1;
    if (!check("valid_frame_after_timeout",
            avic_mstp_rx_parser_feed(&parser, wire, length, on_frame, &result) == 1u &&
            result.count == 1u)) return 1;
    avic_mstp_rx_parser_abort_partial(&parser);
    if (!check("timeout_when_idle_is_noop", parser.malformed_frames == 1u)) return 1;

    if (!check("null_input_is_rejected_safely",
            avic_mstp_rx_parser_feed(&parser, NULL, 1u, on_frame, &result) == 0u)) return 1;
    puts("bacnet_mstp_rx_parser_tests=passed");
    return 0;
}
