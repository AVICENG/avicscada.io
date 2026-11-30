#ifndef AVIC_WORKER_DATA_V1_H
#define AVIC_WORKER_DATA_V1_H

/*
 * AVIC Worker Data Plane v1.0 frame header.
 *
 * All integer fields are unsigned big-endian on the wire. The packed struct
 * is a layout reference only: callers must encode/decode fields explicitly
 * (do not send host-endian struct memory directly).
 *
 * This contract is separate from Rust Supervisor Host Control IPC and
 * Station-to-Station Protocol. v1.0 does not carry physical output commands.
 */
#include <stdint.h>

#define AVIC_WORKER_FRAME_MAGIC       UINT32_C(0x4156574B) /* "AVWK" */
#define AVIC_WORKER_PROTOCOL_MAJOR    UINT16_C(1)
#define AVIC_WORKER_PROTOCOL_MINOR    UINT16_C(0)
#define AVIC_WORKER_HEADER_SIZE       UINT16_C(108)
#define AVIC_WORKER_ID_CAPACITY       64
#define AVIC_WORKER_MAX_PAYLOAD_BYTES UINT32_C(1048576)

enum avic_worker_frame_kind {
    AVIC_WORKER_HELLO           = 1,
    AVIC_WORKER_READY           = 2,
    AVIC_WORKER_TELEMETRY_BATCH = 3,
    AVIC_WORKER_HEARTBEAT       = 4,
    AVIC_WORKER_ACK             = 5,
    AVIC_WORKER_NACK            = 6
};

#pragma pack(push, 1)
struct avic_worker_frame_v1 {
    uint8_t magic_be[4];
    uint8_t protocol_major_be[2];
    uint8_t protocol_minor_be[2];
    uint8_t header_size_be[2];
    uint8_t message_kind_be[2];
    uint8_t flags_be[4];
    uint8_t payload_length_be[4];
    char worker_id[AVIC_WORKER_ID_CAPACITY]; /* ASCII, NUL-padded */
    uint8_t station_generation_be[8];
    uint8_t sequence_be[8];
    uint8_t correlation_id_be[8];
};
#pragma pack(pop)

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(struct avic_worker_frame_v1) == AVIC_WORKER_HEADER_SIZE,
               "AVIC Worker Data Plane v1 header size mismatch");
#endif

#endif /* AVIC_WORKER_DATA_V1_H */
