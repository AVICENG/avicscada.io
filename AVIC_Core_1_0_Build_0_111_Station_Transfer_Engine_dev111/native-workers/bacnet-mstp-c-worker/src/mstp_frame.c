#include "mstp_frame.h"

#include <string.h>

static uint8_t header_crc(const uint8_t *bytes, size_t length)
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

static uint16_t data_crc(const uint8_t *bytes, size_t length)
{
    uint16_t crc = 0xFFFFu;
    for (size_t index = 0; index < length; ++index) {
        crc ^= bytes[index];
        for (unsigned bit = 0; bit < 8u; ++bit) {
            crc = (crc & 1u) != 0u
                ? (uint16_t)((crc >> 1u) ^ 0x8408u)
                : (uint16_t)(crc >> 1u);
        }
    }
    return (uint16_t)~crc;
}

static int frame_type_valid(uint8_t type)
{
    return type <= (uint8_t)AVIC_MSTP_FRAME_REPLY_POSTPONED;
}

static int frame_type_has_no_data(uint8_t type)
{
    return type == (uint8_t)AVIC_MSTP_FRAME_TOKEN ||
        type == (uint8_t)AVIC_MSTP_FRAME_POLL_FOR_MASTER ||
        type == (uint8_t)AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER ||
        type == (uint8_t)AVIC_MSTP_FRAME_REPLY_POSTPONED;
}

static avic_mstp_frame_status validate_fields(uint8_t type, uint8_t destination,
                                               uint8_t source, uint16_t length,
                                               const uint8_t *data)
{
    if (!frame_type_valid(type)) return AVIC_MSTP_FRAME_INVALID_TYPE;
    /* 0..127 are master addresses; 128..254 are slave-only; 255 is broadcast. */
    if (source == 0xFFu) return AVIC_MSTP_FRAME_INVALID_SOURCE;
    if ((type == (uint8_t)AVIC_MSTP_FRAME_TOKEN ||
         type == (uint8_t)AVIC_MSTP_FRAME_POLL_FOR_MASTER ||
         type == (uint8_t)AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER ||
         type == (uint8_t)AVIC_MSTP_FRAME_REPLY_POSTPONED) &&
        (source > 127u || destination > 127u))
        return source > 127u ? AVIC_MSTP_FRAME_INVALID_SOURCE
                             : AVIC_MSTP_FRAME_INVALID_DESTINATION;
    if (length > AVIC_MSTP_MAX_DATA_LENGTH || (length > 0u && !data) ||
        (frame_type_has_no_data(type) && length != 0u) ||
        ((type == (uint8_t)AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY ||
          type == (uint8_t)AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY) && length == 0u)) {
        return AVIC_MSTP_FRAME_INVALID_LENGTH;
    }
    return AVIC_MSTP_FRAME_OK;
}

avic_mstp_frame_status avic_mstp_frame_encode(
    const avic_mstp_frame *frame,
    uint8_t *output,
    size_t output_capacity,
    size_t *output_length)
{
    if (!frame || !output || !output_length) return AVIC_MSTP_FRAME_NULL_ARGUMENT;
    *output_length = 0u;
    avic_mstp_frame_status status = validate_fields(
        (uint8_t)frame->type, frame->destination, frame->source,
        frame->data_length, frame->data);
    if (status != AVIC_MSTP_FRAME_OK) return status;

    size_t required = AVIC_MSTP_HEADER_LENGTH + frame->data_length;
    if (frame->data_length > 0u) required += 2u;
    if (output_capacity < required) return AVIC_MSTP_FRAME_BUFFER_TOO_SMALL;

    output[0] = AVIC_MSTP_PREAMBLE_FIRST;
    output[1] = AVIC_MSTP_PREAMBLE_SECOND;
    output[2] = (uint8_t)frame->type;
    output[3] = frame->destination;
    output[4] = frame->source;
    output[5] = (uint8_t)(frame->data_length >> 8u);
    output[6] = (uint8_t)frame->data_length;
    output[7] = header_crc(output + 2u, 5u);
    if (frame->data_length > 0u) {
        memcpy(output + AVIC_MSTP_HEADER_LENGTH, frame->data, frame->data_length);
        uint16_t crc = data_crc(frame->data, frame->data_length);
        output[AVIC_MSTP_HEADER_LENGTH + frame->data_length] = (uint8_t)crc;
        output[AVIC_MSTP_HEADER_LENGTH + frame->data_length + 1u] = (uint8_t)(crc >> 8u);
    }
    *output_length = required;
    return AVIC_MSTP_FRAME_OK;
}

avic_mstp_frame_status avic_mstp_frame_decode(
    const uint8_t *input,
    size_t input_length,
    avic_mstp_frame *frame,
    uint8_t *data_storage,
    size_t data_capacity)
{
    if (!input || !frame) return AVIC_MSTP_FRAME_NULL_ARGUMENT;
    if (input_length < AVIC_MSTP_HEADER_LENGTH) return AVIC_MSTP_FRAME_TRUNCATED;
    if (input[0] != AVIC_MSTP_PREAMBLE_FIRST ||
        input[1] != AVIC_MSTP_PREAMBLE_SECOND) return AVIC_MSTP_FRAME_BAD_PREAMBLE;
    if (!frame_type_valid(input[2])) return AVIC_MSTP_FRAME_INVALID_TYPE;
    /* 0..127 are master addresses; 128..254 are slave-only; 255 is broadcast. */
    if (input[4] == 0xFFu) return AVIC_MSTP_FRAME_INVALID_SOURCE;
    if ((input[2] == (uint8_t)AVIC_MSTP_FRAME_TOKEN ||
         input[2] == (uint8_t)AVIC_MSTP_FRAME_POLL_FOR_MASTER ||
         input[2] == (uint8_t)AVIC_MSTP_FRAME_REPLY_TO_POLL_FOR_MASTER ||
         input[2] == (uint8_t)AVIC_MSTP_FRAME_REPLY_POSTPONED) &&
        (input[4] > 127u || input[3] > 127u))
        return input[4] > 127u ? AVIC_MSTP_FRAME_INVALID_SOURCE
                               : AVIC_MSTP_FRAME_INVALID_DESTINATION;
    if (header_crc(input + 2u, 5u) != input[7]) return AVIC_MSTP_FRAME_BAD_HEADER_CRC;

    uint16_t length = (uint16_t)(((uint16_t)input[5] << 8u) | input[6]);
    if (length > AVIC_MSTP_MAX_DATA_LENGTH ||
        (frame_type_has_no_data(input[2]) && length != 0u) ||
        ((input[2] == (uint8_t)AVIC_MSTP_FRAME_DATA_EXPECTING_REPLY ||
          input[2] == (uint8_t)AVIC_MSTP_FRAME_DATA_NOT_EXPECTING_REPLY) && length == 0u)) {
        return AVIC_MSTP_FRAME_INVALID_LENGTH;
    }
    size_t expected = AVIC_MSTP_HEADER_LENGTH + length + (length > 0u ? 2u : 0u);
    if (input_length < expected) return AVIC_MSTP_FRAME_TRUNCATED;
    /* BACnet MS/TP permits at most one 0xFF pad octet after a complete frame. */
    if (input_length == expected + 1u) {
        if (input[expected] != 0xFFu) return AVIC_MSTP_FRAME_INVALID_LENGTH;
    } else if (input_length != expected) {
        return AVIC_MSTP_FRAME_INVALID_LENGTH;
    }
    if (length > 0u) {
        if (!data_storage || data_capacity < length) return AVIC_MSTP_FRAME_BUFFER_TOO_SMALL;
        uint16_t received = (uint16_t)input[AVIC_MSTP_HEADER_LENGTH + length] |
            (uint16_t)((uint16_t)input[AVIC_MSTP_HEADER_LENGTH + length + 1u] << 8u);
        if (data_crc(input + AVIC_MSTP_HEADER_LENGTH, length) != received)
            return AVIC_MSTP_FRAME_BAD_DATA_CRC;
        memcpy(data_storage, input + AVIC_MSTP_HEADER_LENGTH, length);
    }

    frame->type = (avic_mstp_frame_type)input[2];
    frame->destination = input[3];
    frame->source = input[4];
    frame->data_length = length;
    frame->data = length > 0u ? data_storage : NULL;
    return AVIC_MSTP_FRAME_OK;
}

const char *avic_mstp_frame_status_string(avic_mstp_frame_status status)
{
    switch (status) {
    case AVIC_MSTP_FRAME_OK: return "ok";
    case AVIC_MSTP_FRAME_NULL_ARGUMENT: return "null_argument";
    case AVIC_MSTP_FRAME_INVALID_TYPE: return "invalid_type";
    case AVIC_MSTP_FRAME_INVALID_SOURCE: return "invalid_source";
    case AVIC_MSTP_FRAME_INVALID_DESTINATION: return "invalid_destination";
    case AVIC_MSTP_FRAME_INVALID_LENGTH: return "invalid_length";
    case AVIC_MSTP_FRAME_BUFFER_TOO_SMALL: return "buffer_too_small";
    case AVIC_MSTP_FRAME_TRUNCATED: return "truncated";
    case AVIC_MSTP_FRAME_BAD_PREAMBLE: return "bad_preamble";
    case AVIC_MSTP_FRAME_BAD_HEADER_CRC: return "bad_header_crc";
    case AVIC_MSTP_FRAME_BAD_DATA_CRC: return "bad_data_crc";
    default: return "unknown";
    }
}
