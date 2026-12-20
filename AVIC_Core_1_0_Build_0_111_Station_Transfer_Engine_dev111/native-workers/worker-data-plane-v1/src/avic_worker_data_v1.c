#include "avic_worker_data_v1.h"

#include <string.h>

static void put_u16(uint8_t *out, uint16_t value) {
    out[0] = (uint8_t)(value >> 8);
    out[1] = (uint8_t)value;
}
static void put_u32(uint8_t *out, uint32_t value) {
    out[0] = (uint8_t)(value >> 24);
    out[1] = (uint8_t)(value >> 16);
    out[2] = (uint8_t)(value >> 8);
    out[3] = (uint8_t)value;
}
static void put_u64(uint8_t *out, uint64_t value) {
    for (size_t i = 0; i < 8; ++i)
        out[i] = (uint8_t)(value >> (56u - (unsigned)(i * 8u)));
}
static uint16_t get_u16(const uint8_t *in) {
    return (uint16_t)(((uint16_t)in[0] << 8) | in[1]);
}
static uint32_t get_u32(const uint8_t *in) {
    return ((uint32_t)in[0] << 24) | ((uint32_t)in[1] << 16)
         | ((uint32_t)in[2] << 8) | (uint32_t)in[3];
}
static uint64_t get_u64(const uint8_t *in) {
    uint64_t value = 0;
    for (size_t i = 0; i < 8; ++i) value = (value << 8) | in[i];
    return value;
}
static int valid_kind(uint16_t kind) {
    return kind == AVIC_WORKER_HELLO || kind == AVIC_WORKER_READY
        || kind == AVIC_WORKER_TELEMETRY_BATCH || kind == AVIC_WORKER_ACK
        || kind == AVIC_WORKER_NACK || kind == AVIC_WORKER_BACNET_SERVER_REQUEST
        || kind == AVIC_WORKER_BACNET_SERVER_RESPONSE
        || kind == AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST
        || kind == AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE;
}
static int valid_worker_id(const char *id, size_t *length) {
    if (!id || !*id) return 0;
    size_t n = 0;
    while (id[n] != '\0') {
        unsigned char c = (unsigned char)id[n];
        if (n >= AVIC_WORKER_ID_CAPACITY - 1u) return 0;
        if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')
              || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == ':' || c == '-'))
            return 0;
        ++n;
    }
    if (length) *length = n;
    return 1;
}
static avic_worker_frame_status validate_fields(
    uint16_t kind, uint32_t flags, const char *worker_id,
    uint64_t generation, uint64_t sequence, uint64_t correlation,
    uint32_t payload_length) {
    if (!valid_kind(kind)) return AVIC_WORKER_FRAME_UNKNOWN_KIND;
    if (flags != 0) return AVIC_WORKER_FRAME_UNSUPPORTED_FLAGS;
    if (payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES)
        return AVIC_WORKER_FRAME_PAYLOAD_TOO_LARGE;
    if (!valid_worker_id(worker_id, NULL)) return AVIC_WORKER_FRAME_INVALID_WORKER_ID;
    if (kind != AVIC_WORKER_HELLO && generation == 0)
        return AVIC_WORKER_FRAME_INVALID_GENERATION;
    if ((kind == AVIC_WORKER_TELEMETRY_BATCH || kind == AVIC_WORKER_BACNET_SERVER_REQUEST
         || kind == AVIC_WORKER_BACNET_SERVER_RESPONSE
         || kind == AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST
         || kind == AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE) && sequence == 0)
        return AVIC_WORKER_FRAME_INVALID_SEQUENCE;
    if ((kind == AVIC_WORKER_HELLO || kind == AVIC_WORKER_READY)
        && payload_length != 0)
        return AVIC_WORKER_FRAME_INVALID_MESSAGE_SHAPE;
    if ((kind == AVIC_WORKER_TELEMETRY_BATCH || kind == AVIC_WORKER_ACK
         || kind == AVIC_WORKER_NACK || kind == AVIC_WORKER_BACNET_SERVER_REQUEST
          || kind == AVIC_WORKER_BACNET_SERVER_RESPONSE
          || kind == AVIC_WORKER_BACNET_COV_DELIVERY_REQUEST
          || kind == AVIC_WORKER_BACNET_COV_DELIVERY_RESPONSE) && correlation == 0)
        return AVIC_WORKER_FRAME_INVALID_MESSAGE_SHAPE;
    return AVIC_WORKER_FRAME_OK;
}

avic_worker_frame_status avic_worker_frame_encode(
    uint8_t *output, size_t output_capacity,
    const avic_worker_frame_fields *fields,
    const uint8_t *payload, size_t payload_length, size_t *written) {
    if (written) *written = 0;
    if (!output || !fields || !written || (payload_length > 0 && !payload))
        return AVIC_WORKER_FRAME_INVALID_ARGUMENT;
    if (payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES)
        return AVIC_WORKER_FRAME_PAYLOAD_TOO_LARGE;
    size_t total = AVIC_WORKER_HEADER_SIZE + payload_length;
    if (output_capacity < total) return AVIC_WORKER_FRAME_BUFFER_TOO_SMALL;
    avic_worker_frame_status status = validate_fields(
        fields->message_kind, fields->flags, fields->worker_id,
        fields->station_generation, fields->sequence, fields->correlation_id,
        (uint32_t)payload_length);
    if (status != AVIC_WORKER_FRAME_OK) return status;

    memset(output, 0, AVIC_WORKER_HEADER_SIZE);
    put_u32(output + 0, AVIC_WORKER_FRAME_MAGIC);
    put_u16(output + 4, AVIC_WORKER_PROTOCOL_MAJOR);
    put_u16(output + 6, AVIC_WORKER_PROTOCOL_MINOR);
    put_u16(output + 8, AVIC_WORKER_HEADER_SIZE);
    put_u16(output + 10, fields->message_kind);
    put_u32(output + 12, fields->flags);
    put_u32(output + 16, (uint32_t)payload_length);
    size_t worker_id_length = strlen(fields->worker_id);
    memcpy(output + 20, fields->worker_id, worker_id_length);
    put_u64(output + 84, fields->station_generation);
    put_u64(output + 92, fields->sequence);
    put_u64(output + 100, fields->correlation_id);
    if (payload_length) memcpy(output + AVIC_WORKER_HEADER_SIZE, payload, payload_length);
    *written = total;
    return AVIC_WORKER_FRAME_OK;
}

avic_worker_frame_status avic_worker_frame_decode(
    const uint8_t *frame, size_t frame_length, avic_worker_frame_view *view) {
    if (!frame || !view) return AVIC_WORKER_FRAME_INVALID_ARGUMENT;
    if (frame_length < AVIC_WORKER_HEADER_SIZE)
        return AVIC_WORKER_FRAME_TRUNCATED_HEADER;
    if (get_u32(frame) != AVIC_WORKER_FRAME_MAGIC) return AVIC_WORKER_FRAME_BAD_MAGIC;
    if (get_u16(frame + 4) != AVIC_WORKER_PROTOCOL_MAJOR)
        return AVIC_WORKER_FRAME_UNSUPPORTED_MAJOR;
    if (get_u16(frame + 6) > AVIC_WORKER_PROTOCOL_MINOR)
        return AVIC_WORKER_FRAME_UNSUPPORTED_MINOR;
    if (get_u16(frame + 8) != AVIC_WORKER_HEADER_SIZE)
        return AVIC_WORKER_FRAME_INVALID_HEADER_SIZE;

    uint16_t kind = get_u16(frame + 10);
    uint32_t flags = get_u32(frame + 12);
    uint32_t payload_length = get_u32(frame + 16);
    /* Keep rejection precedence aligned with the Rust reference validator. */
    if (!valid_kind(kind)) return AVIC_WORKER_FRAME_UNKNOWN_KIND;
    if (flags != 0) return AVIC_WORKER_FRAME_UNSUPPORTED_FLAGS;
    if (payload_length > AVIC_WORKER_MAX_PAYLOAD_BYTES)
        return AVIC_WORKER_FRAME_PAYLOAD_TOO_LARGE;
    size_t expected = (size_t)AVIC_WORKER_HEADER_SIZE + payload_length;
    if (frame_length != expected) return AVIC_WORKER_FRAME_LENGTH_MISMATCH;

    const uint8_t *id = frame + 20;
    size_t nul = 0;
    while (nul < AVIC_WORKER_ID_CAPACITY && id[nul] != 0) ++nul;
    if (nul == 0 || nul == AVIC_WORKER_ID_CAPACITY)
        return AVIC_WORKER_FRAME_INVALID_WORKER_ID;
    for (size_t i = nul; i < AVIC_WORKER_ID_CAPACITY; ++i)
        if (id[i] != 0) return AVIC_WORKER_FRAME_INVALID_WORKER_ID;
    char worker_id[AVIC_WORKER_ID_CAPACITY];
    memcpy(worker_id, id, nul);
    worker_id[nul] = '\0';
    if (!valid_worker_id(worker_id, NULL)) return AVIC_WORKER_FRAME_INVALID_WORKER_ID;

    uint64_t generation = get_u64(frame + 84);
    uint64_t sequence = get_u64(frame + 92);
    uint64_t correlation = get_u64(frame + 100);
    avic_worker_frame_status status = validate_fields(
        kind, flags, worker_id, generation, sequence, correlation, payload_length);
    if (status != AVIC_WORKER_FRAME_OK) return status;

    memset(view, 0, sizeof(*view));
    view->message_kind = kind;
    view->flags = flags;
    memcpy(view->worker_id, worker_id, nul + 1u);
    view->station_generation = generation;
    view->sequence = sequence;
    view->correlation_id = correlation;
    view->payload_length = payload_length;
    view->payload = frame + AVIC_WORKER_HEADER_SIZE;
    return AVIC_WORKER_FRAME_OK;
}

const char *avic_worker_frame_status_string(avic_worker_frame_status status) {
    static const char *const names[] = {
        "ok", "invalid_argument", "buffer_too_small", "truncated_header",
        "bad_magic", "unsupported_major", "unsupported_minor", "invalid_header_size",
        "unknown_kind", "unsupported_flags", "payload_too_large", "length_mismatch",
        "invalid_worker_id", "invalid_generation", "invalid_sequence", "invalid_message_shape"
    };
    size_t index = (size_t)status;
    return index < sizeof(names) / sizeof(names[0]) ? names[index] : "unknown_status";
}
