#ifndef AVIC_WORKER_PAYLOAD_V1_H
#define AVIC_WORKER_PAYLOAD_V1_H

#include <stddef.h>
#include <stdint.h>

#define AVIC_WORKER_TELEMETRY_MAGIC UINT32_C(0x41565450) /* AVTP */
#define AVIC_WORKER_TELEMETRY_SCHEMA_VERSION UINT16_C(1)
#define AVIC_WORKER_TELEMETRY_HEADER_SIZE 8u
#define AVIC_WORKER_TELEMETRY_ITEM_HEADER_SIZE 30u
#define AVIC_WORKER_TELEMETRY_MAX_ITEMS 4096u
#define AVIC_WORKER_POINT_ID_MAX_BYTES 256u
#define AVIC_WORKER_TEXT_MAX_BYTES 4096u

enum avic_worker_value_type {
    AVIC_WORKER_VALUE_NULL = 0,
    AVIC_WORKER_VALUE_BOOL = 1,
    AVIC_WORKER_VALUE_I64 = 2,
    AVIC_WORKER_VALUE_U64 = 3,
    AVIC_WORKER_VALUE_F64 = 4,
    AVIC_WORKER_VALUE_UTF8 = 5
};

enum avic_worker_point_quality {
    AVIC_WORKER_QUALITY_GOOD = 0,
    AVIC_WORKER_QUALITY_UNCERTAIN = 1,
    AVIC_WORKER_QUALITY_BAD = 2,
    AVIC_WORKER_QUALITY_COMM_LOST = 3
};

typedef struct avic_worker_telemetry_text {
    const uint8_t *bytes;
    uint32_t length;
} avic_worker_telemetry_text;

typedef struct avic_worker_telemetry_value {
    uint8_t boolean_value;
    int64_t signed_value;
    uint64_t unsigned_value;
    double real_value;
    avic_worker_telemetry_text text_value;
} avic_worker_telemetry_value;

typedef struct avic_worker_telemetry_item {
    const char *point_id;
    uint8_t value_type;
    uint8_t quality;
    uint64_t sequence;
    /* Zero means that the source timestamp is unavailable. */
    uint64_t source_timestamp_ns;
    uint32_t status_flags;
    avic_worker_telemetry_value value;
} avic_worker_telemetry_item;

typedef enum avic_worker_payload_status {
    AVIC_WORKER_PAYLOAD_OK = 0,
    AVIC_WORKER_PAYLOAD_INVALID_ARGUMENT,
    AVIC_WORKER_PAYLOAD_BUFFER_TOO_SMALL,
    AVIC_WORKER_PAYLOAD_INVALID_ITEM_COUNT,
    AVIC_WORKER_PAYLOAD_INVALID_POINT_ID,
    AVIC_WORKER_PAYLOAD_INVALID_VALUE_TYPE,
    AVIC_WORKER_PAYLOAD_INVALID_VALUE,
    AVIC_WORKER_PAYLOAD_INVALID_QUALITY,
    AVIC_WORKER_PAYLOAD_INVALID_SEQUENCE,
    AVIC_WORKER_PAYLOAD_INVALID_UTF8,
    AVIC_WORKER_PAYLOAD_TOO_LARGE
} avic_worker_payload_status;

/*
 * Encode one complete binary AVTP telemetry batch.
 * Integers and IEEE-754 values use network byte order. The encoder validates
 * the entire batch before writing any output bytes.
 */
avic_worker_payload_status avic_worker_telemetry_batch_encode(
    const avic_worker_telemetry_item *items,
    size_t item_count,
    uint8_t *output,
    size_t output_capacity,
    size_t *written);

const char *avic_worker_payload_status_string(avic_worker_payload_status status);

#endif
