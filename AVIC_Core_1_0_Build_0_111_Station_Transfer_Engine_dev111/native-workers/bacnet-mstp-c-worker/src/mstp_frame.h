#ifndef AVIC_MSTP_FRAME_H
#define AVIC_MSTP_FRAME_H

#include <stddef.h>
#include <stdint.h>

#define AVIC_MSTP_PREAMBLE_FIRST 0x55u
#define AVIC_MSTP_PREAMBLE_SECOND 0xFFu
#define AVIC_MSTP_MAX_DATA_LENGTH 501u
#define AVIC_MSTP_HEADER_LENGTH 8u
#define AVIC_MSTP_MAX_FRAME_LENGTH (AVIC_MSTP_HEADER_LENGTH + AVIC_MSTP_MAX_DATA_LENGTH + 3u)

typedef enum avic_mstp_frame_type {
    AVIC_MSTP_FRAME_TOKEN = 0,
    AVIC_MSTP_FRAME_POLL_FOR_MASTER = 1,
    AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER = 2,
    AVIC_MSTP_FRAME_TEST_REQUEST = 3,
    AVIC_MSTP_FRAME_TEST_RESPONSE = 4,
    AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY = 5,
    AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY = 6,
    AVIC_MSTP_FRAME_REPLY_POSTPONED = 7
} avic_mstp_frame_type;

typedef struct avic_mstp_frame {
    avic_mstp_frame_type type;
    uint8_t destination;
    uint8_t source;
    uint16_t data_length;
    const uint8_t *data;
} avic_mstp_frame;

typedef enum avic_mstp_frame_status {
    AVIC_MSTP_FRAME_OK = 0,
    AVIC_MSTP_FRAME_NULL_ARGUMENT,
    AVIC_MSTP_FRAME_INVALID_TYPE,
    AVIC_MSTP_FRAME_INVALID_SOURCE,
    AVIC_MSTP_FRAME_INVALID_DESTINATION,
    AVIC_MSTP_FRAME_INVALID_LENGTH,
    AVIC_MSTP_FRAME_BUFFER_TOO_SMALL,
    AVIC_MSTP_FRAME_TRUNCATED,
    AVIC_MSTP_FRAME_BAD_PREAMBLE,
    AVIC_MSTP_FRAME_BAD_HEADER_CRC,
    AVIC_MSTP_FRAME_BAD_DATA_CRC
} avic_mstp_frame_status;

avic_mstp_frame_status avic_mstp_frame_encode(
    const avic_mstp_frame *frame,
    uint8_t *output,
    size_t output_capacity,
    size_t *output_length);

avic_mstp_frame_status avic_mstp_frame_decode(
    const uint8_t *input,
    size_t input_length,
    avic_mstp_frame *frame,
    uint8_t *data_storage,
    size_t data_capacity);

const char *avic_mstp_frame_status_string(avic_mstp_frame_status status);

#endif
