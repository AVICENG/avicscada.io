#include "mstp_rx_parser.h"

#include <string.h>

static void reset_candidate(avic_mstp_rx_parser *parser)
{
    parser->bytes_used = 0u;
    parser->expected_length = 0u;
    parser->state = AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST;
}

void avic_mstp_rx_parser_init(avic_mstp_rx_parser *parser)
{
    if (!parser) return;
    memset(parser, 0, sizeof(*parser));
    parser->state = AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST;
}

void avic_mstp_rx_parser_abort_partial(avic_mstp_rx_parser *parser)
{
    if (!parser) return;
    if (parser->state != AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST ||
        parser->bytes_used != 0u) {
        ++parser->malformed_frames;
    }
    reset_candidate(parser);
}

static void accept_complete_frame(avic_mstp_rx_parser *parser,
                                  avic_mstp_frame_callback callback,
                                  void *context,
                                  size_t *accepted)
{
    avic_mstp_frame frame;
    avic_mstp_frame_status status = avic_mstp_frame_decode(
        parser->frame_buffer, parser->bytes_used, &frame,
        parser->data_storage, sizeof(parser->data_storage));
    if (status == AVIC_MSTP_FRAME_OK) {
        ++parser->frames_ok;
        ++(*accepted);
        if (callback) callback(&frame, context);
    } else if (status == AVIC_MSTP_FRAME_BAD_HEADER_CRC) {
        ++parser->bad_header_crc;
    } else if (status == AVIC_MSTP_FRAME_BAD_DATA_CRC) {
        ++parser->bad_data_crc;
    } else {
        ++parser->malformed_frames;
    }
    reset_candidate(parser);
}

size_t avic_mstp_rx_parser_feed(
    avic_mstp_rx_parser *parser,
    const uint8_t *bytes,
    size_t length,
    avic_mstp_frame_callback callback,
    void *context)
{
    if (!parser || (!bytes && length > 0u)) return 0u;
    size_t accepted = 0u;
    for (size_t index = 0; index < length; ++index) {
        uint8_t byte = bytes[index];
        switch (parser->state) {
        case AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST:
            if (byte == AVIC_MSTP_PREAMBLE_FIRST) {
                parser->frame_buffer[0] = byte;
                parser->bytes_used = 1u;
                parser->state = AVIC_MSTP_RX_SEEK_PREAMBLE_SECOND;
            } else {
                ++parser->discarded_bytes;
            }
            break;

        case AVIC_MSTP_RX_SEEK_PREAMBLE_SECOND:
            if (byte == AVIC_MSTP_PREAMBLE_SECOND) {
                parser->frame_buffer[1] = byte;
                parser->bytes_used = 2u;
                parser->state = AVIC_MSTP_RX_HEADER;
            } else if (byte == AVIC_MSTP_PREAMBLE_FIRST) {
                parser->frame_buffer[0] = byte;
                parser->bytes_used = 1u;
            } else {
                parser->discarded_bytes += 2u;
                reset_candidate(parser);
            }
            break;

        case AVIC_MSTP_RX_HEADER:
            if (parser->bytes_used >= AVIC_MSTP_HEADER_LENGTH) {
                ++parser->malformed_frames;
                reset_candidate(parser);
                if (byte == AVIC_MSTP_PREAMBLE_FIRST) {
                    parser->frame_buffer[0] = byte;
                    parser->bytes_used = 1u;
                    parser->state = AVIC_MSTP_RX_SEEK_PREAMBLE_SECOND;
                } else {
                    ++parser->discarded_bytes;
                }
                break;
            }
            parser->frame_buffer[parser->bytes_used++] = byte;
            if (parser->bytes_used == AVIC_MSTP_HEADER_LENGTH) {
                avic_mstp_frame header;
                avic_mstp_frame_status status = avic_mstp_frame_decode(
                    parser->frame_buffer, parser->bytes_used, &header,
                    parser->data_storage, sizeof(parser->data_storage));
                if (status == AVIC_MSTP_FRAME_OK) {
                    accept_complete_frame(parser, callback, context, &accepted);
                } else if (status == AVIC_MSTP_FRAME_TRUNCATED) {
                    uint16_t data_length = (uint16_t)(
                        ((uint16_t)parser->frame_buffer[5] << 8u) |
                        parser->frame_buffer[6]);
                    parser->expected_length = AVIC_MSTP_HEADER_LENGTH +
                        (size_t)data_length + 2u;
                    if (parser->expected_length > sizeof(parser->frame_buffer)) {
                        ++parser->malformed_frames;
                        reset_candidate(parser);
                    } else {
                        parser->state = AVIC_MSTP_RX_DATA;
                    }
                } else {
                    if (status == AVIC_MSTP_FRAME_BAD_HEADER_CRC)
                        ++parser->bad_header_crc;
                    else
                        ++parser->malformed_frames;
                    reset_candidate(parser);
                }
            }
            break;

        case AVIC_MSTP_RX_DATA:
            if (parser->bytes_used >= sizeof(parser->frame_buffer)) {
                ++parser->malformed_frames;
                reset_candidate(parser);
                if (byte == AVIC_MSTP_PREAMBLE_FIRST) {
                    parser->frame_buffer[0] = byte;
                    parser->bytes_used = 1u;
                    parser->state = AVIC_MSTP_RX_SEEK_PREAMBLE_SECOND;
                } else {
                    ++parser->discarded_bytes;
                }
                break;
            }
            parser->frame_buffer[parser->bytes_used++] = byte;
            if (parser->bytes_used == parser->expected_length)
                accept_complete_frame(parser, callback, context, &accepted);
            break;

        default:
            ++parser->malformed_frames;
            reset_candidate(parser);
            if (byte == AVIC_MSTP_PREAMBLE_FIRST) {
                parser->frame_buffer[0] = byte;
                parser->bytes_used = 1u;
                parser->state = AVIC_MSTP_RX_SEEK_PREAMBLE_SECOND;
            } else {
                ++parser->discarded_bytes;
            }
            break;
        }
    }
    return accepted;
}
