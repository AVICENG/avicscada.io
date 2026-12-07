#ifndef AVIC_AVAQ_V1_H
#define AVIC_AVAQ_V1_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_AVAQ_MAGIC UINT32_C(0x41564151) /* AVAQ */
#define AVIC_AVAQ_MAJOR UINT16_C(1)
#define AVIC_AVAQ_MINOR UINT16_C(0)
#define AVIC_AVAQ_HEADER_SIZE 36u
#define AVIC_AVAQ_MAX_PAYLOAD UINT32_C(1048576)
#define AVIC_AVAQ_MAX_FRAME (AVIC_AVAQ_HEADER_SIZE + AVIC_AVAQ_MAX_PAYLOAD)

typedef enum avic_avaq_kind {
    AVIC_AVAQ_READ_REQUEST = 1,
    AVIC_AVAQ_DISPATCH_ACCEPTED = 2,
    AVIC_AVAQ_PROTOCOL_RESPONSE = 3,
    AVIC_AVAQ_READ_RESULT = 4,
    AVIC_AVAQ_NACK = 5
} avic_avaq_kind;

typedef enum avic_avaq_status {
    AVIC_AVAQ_OK = 0,
    AVIC_AVAQ_INVALID_ARGUMENT,
    AVIC_AVAQ_BUFFER_TOO_SMALL,
    AVIC_AVAQ_TRUNCATED_HEADER,
    AVIC_AVAQ_BAD_MAGIC,
    AVIC_AVAQ_UNSUPPORTED_VERSION,
    AVIC_AVAQ_INVALID_HEADER_SIZE,
    AVIC_AVAQ_UNKNOWN_KIND,
    AVIC_AVAQ_UNSUPPORTED_FLAGS,
    AVIC_AVAQ_PAYLOAD_TOO_LARGE,
    AVIC_AVAQ_LENGTH_MISMATCH,
    AVIC_AVAQ_ZERO_SEQUENCE,
    AVIC_AVAQ_ZERO_CORRELATION,
    AVIC_AVAQ_IO_ERROR,
    AVIC_AVAQ_IO_TIMEOUT
} avic_avaq_status;

typedef struct avic_avaq_frame_view {
    uint16_t kind;
    uint32_t flags;
    uint32_t payload_length;
    uint64_t sequence;
    uint64_t correlation_id;
    const uint8_t *payload; /* borrowed from the caller-owned frame */
} avic_avaq_frame_view;

/* Encode/decode one complete AVAQ v1 frame. Payload is opaque JSON bytes;
 * typed request/result validation remains in the shared contract layer. */
avic_avaq_status avic_avaq_encode(
    uint8_t *output, size_t output_capacity, uint16_t kind,
    uint64_t sequence, uint64_t correlation_id,
    const uint8_t *payload, size_t payload_length, size_t *written);

avic_avaq_status avic_avaq_decode(
    const uint8_t *frame, size_t frame_length, avic_avaq_frame_view *view);

/* Transport-neutral exact I/O. Implementations must enforce a finite deadline
 * and authenticate the OS peer before passing callbacks to this API. */
typedef int (*avic_avaq_read_fn)(void *context, uint8_t *buffer, size_t length);
typedef int (*avic_avaq_write_fn)(void *context, const uint8_t *buffer, size_t length);

avic_avaq_status avic_avaq_read_frame(
    avic_avaq_read_fn read_fn, void *context,
    uint8_t *frame_buffer, size_t frame_capacity,
    avic_avaq_frame_view *view);

avic_avaq_status avic_avaq_write_frame(
    avic_avaq_write_fn write_fn, void *context,
    const uint8_t *frame, size_t frame_length);

const char *avic_avaq_status_string(avic_avaq_status status);

#ifdef __cplusplus
}
#endif
#endif
