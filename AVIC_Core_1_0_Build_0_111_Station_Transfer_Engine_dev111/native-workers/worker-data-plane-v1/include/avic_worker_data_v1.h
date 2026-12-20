#ifndef AVIC_WORKER_DATA_V1_H
#define AVIC_WORKER_DATA_V1_H

#include <stddef.h>
#include <stdint.h>

#define AVIC_WORKER_FRAME_MAGIC       UINT32_C(0x4156574B)
#define AVIC_WORKER_PROTOCOL_MAJOR    UINT16_C(1)
#define AVIC_WORKER_PROTOCOL_MINOR    UINT16_C(0)
#define AVIC_WORKER_HEADER_SIZE       UINT16_C(108)
#define AVIC_WORKER_ID_CAPACITY       64
#define AVIC_WORKER_MAX_PAYLOAD_BYTES UINT32_C(1048576)
#define AVIC_WORKER_MAX_FRAME_BYTES (AVIC_WORKER_HEADER_SIZE + AVIC_WORKER_MAX_PAYLOAD_BYTES)

enum avic_worker_frame_kind {
    AVIC_WORKER_HELLO = 1,
    AVIC_WORKER_READY = 2,
    AVIC_WORKER_TELEMETRY_BATCH = 3,
    /* Kind 4 reserved: process heartbeat uses the Supervisor-owned lifecycle control stream. */
    AVIC_WORKER_ACK = 5,
    AVIC_WORKER_NACK = 6,
    AVIC_WORKER_BACNET_SERVER_REQUEST = 7,
    AVIC_WORKER_BACNET_SERVER_RESPONSE = 8,
    AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST = 9,
    AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE = 10
};

typedef struct avic_worker_frame_fields {
    uint16_t message_kind;
    uint32_t flags;
    const char *worker_id;
    uint64_t station_generation;
    uint64_t sequence;
    uint64_t correlation_id;
} avic_worker_frame_fields;

typedef struct avic_worker_frame_view {
    uint16_t message_kind;
    uint32_t flags;
    char worker_id[AVIC_WORKER_ID_CAPACITY];
    uint64_t station_generation;
    uint64_t sequence;
    uint64_t correlation_id;
    uint32_t payload_length;
    const uint8_t *payload; /* borrowed view into caller-owned frame */
} avic_worker_frame_view;

typedef enum avic_worker_frame_status {
    AVIC_WORKER_FRAME_OK = 0,
    AVIC_WORKER_FRAME_INVALID_ARGUMENT,
    AVIC_WORKER_FRAME_BUFFER_TOO_SMALL,
    AVIC_WORKER_FRAME_TRUNCATED_HEADER,
    AVIC_WORKER_FRAME_BAD_MAGIC,
    AVIC_WORKER_FRAME_UNSUPPORTED_MAJOR,
    AVIC_WORKER_FRAME_UNSUPPORTED_MINOR,
    AVIC_WORKER_FRAME_INVALID_HEADER_SIZE,
    AVIC_WORKER_FRAME_UNKNOWN_KIND,
    AVIC_WORKER_FRAME_UNSUPPORTED_FLAGS,
    AVIC_WORKER_FRAME_PAYLOAD_TOO_LARGE,
    AVIC_WORKER_FRAME_LENGTH_MISMATCH,
    AVIC_WORKER_FRAME_INVALID_WORKER_ID,
    AVIC_WORKER_FRAME_INVALID_GENERATION,
    AVIC_WORKER_FRAME_INVALID_SEQUENCE,
    AVIC_WORKER_FRAME_INVALID_MESSAGE_SHAPE
} avic_worker_frame_status;

avic_worker_frame_status avic_worker_frame_encode(
    uint8_t *output, size_t output_capacity,
    const avic_worker_frame_fields *fields,
    const uint8_t *payload, size_t payload_length, size_t *written);

avic_worker_frame_status avic_worker_frame_decode(
    const uint8_t *frame, size_t frame_length, avic_worker_frame_view *view);

const char *avic_worker_frame_status_string(avic_worker_frame_status status);

#endif
