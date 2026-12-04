#ifndef AVIC_MSTP_RX_PARSER_H
#define AVIC_MSTP_RX_PARSER_H

#include "mstp_frame.h"

#include <stddef.h>
#include <stdint.h>

typedef void (*avic_mstp_frame_callback)(const avic_mstp_frame *frame, void *context);

typedef enum avic_mstp_rx_state {
    AVIC_MSTP_RX_SEEK_PREAMBLE_FIRST = 0,
    AVIC_MSTP_RX_SEEK_PREAMBLE_SECOND,
    AVIC_MSTP_RX_HEADER,
    AVIC_MSTP_RX_DATA
} avic_mstp_rx_state;

typedef struct avic_mstp_rx_parser {
    uint8_t frame_buffer[AVIC_MSTP_MAX_FRAME_LENGTH];
    uint8_t data_storage[AVIC_MSTP_MAX_DATA_LENGTH];
    size_t bytes_used;
    size_t expected_length;
    avic_mstp_rx_state state;
    uint64_t frames_ok;
    uint64_t bad_header_crc;
    uint64_t bad_data_crc;
    uint64_t malformed_frames;
    uint64_t discarded_bytes;
} avic_mstp_rx_parser;

void avic_mstp_rx_parser_init(avic_mstp_rx_parser *parser);

/* Abort an incomplete candidate after the serial inter-octet timeout. */
void avic_mstp_rx_parser_abort_partial(avic_mstp_rx_parser *parser);

/* Incrementally consumes a serial byte stream; no allocation and bounded memory. */
size_t avic_mstp_rx_parser_feed(
    avic_mstp_rx_parser *parser,
    const uint8_t *bytes,
    size_t length,
    avic_mstp_frame_callback callback,
    void *context);

#endif
