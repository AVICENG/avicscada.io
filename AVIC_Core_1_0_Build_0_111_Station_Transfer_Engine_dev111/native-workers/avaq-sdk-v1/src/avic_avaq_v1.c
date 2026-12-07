#include "avic_avaq_v1.h"

#include <string.h>

static uint16_t get_u16(const uint8_t *p) {
    return (uint16_t)(((uint16_t)p[0] << 8) | p[1]);
}
static uint32_t get_u32(const uint8_t *p) {
    return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16)
         | ((uint32_t)p[2] << 8) | (uint32_t)p[3];
}
static uint64_t get_u64(const uint8_t *p) {
    uint64_t value = 0;
    for (size_t i = 0; i < 8u; ++i) value = (value << 8) | p[i];
    return value;
}
static void put_u16(uint8_t *p, uint16_t v) {
    p[0] = (uint8_t)(v >> 8); p[1] = (uint8_t)v;
}
static void put_u32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v >> 24); p[1] = (uint8_t)(v >> 16);
    p[2] = (uint8_t)(v >> 8); p[3] = (uint8_t)v;
}
static void put_u64(uint8_t *p, uint64_t v) {
    for (size_t i = 0; i < 8u; ++i) p[i] = (uint8_t)(v >> (56u - (unsigned)i * 8u));
}
static int valid_kind(uint16_t kind) { return kind >= AVIC_AVAQ_READ_REQUEST && kind <= AVIC_AVAQ_NACK; }

avic_avaq_status avic_avaq_encode(
    uint8_t *out, size_t cap, uint16_t kind, uint64_t seq, uint64_t correlation,
    const uint8_t *payload, size_t payload_len, size_t *written) {
    if (written) *written = 0;
    if (!out || !written || (!payload && payload_len) || !valid_kind(kind))
        return AVIC_AVAQ_INVALID_ARGUMENT;
    if (seq == 0) return AVIC_AVAQ_ZERO_SEQUENCE;
    if (correlation == 0) return AVIC_AVAQ_ZERO_CORRELATION;
    if (payload_len > AVIC_AVAQ_MAX_PAYLOAD) return AVIC_AVAQ_PAYLOAD_TOO_LARGE;
    if (cap < AVIC_AVAQ_HEADER_SIZE + payload_len) return AVIC_AVAQ_BUFFER_TOO_SMALL;
    memset(out, 0, AVIC_AVAQ_HEADER_SIZE);
    put_u32(out, AVIC_AVAQ_MAGIC);
    put_u16(out + 4, AVIC_AVAQ_MAJOR);
    put_u16(out + 6, AVIC_AVAQ_MINOR);
    put_u16(out + 8, AVIC_AVAQ_HEADER_SIZE);
    put_u16(out + 10, kind);
    put_u32(out + 12, 0);
    put_u32(out + 16, (uint32_t)payload_len);
    put_u64(out + 20, seq);
    put_u64(out + 28, correlation);
    if (payload_len) memcpy(out + AVIC_AVAQ_HEADER_SIZE, payload, payload_len);
    *written = AVIC_AVAQ_HEADER_SIZE + payload_len;
    return AVIC_AVAQ_OK;
}

avic_avaq_status avic_avaq_decode(
    const uint8_t *frame, size_t length, avic_avaq_frame_view *view) {
    uint32_t payload_len;
    if (!frame || !view) return AVIC_AVAQ_INVALID_ARGUMENT;
    memset(view, 0, sizeof(*view));
    if (length < AVIC_AVAQ_HEADER_SIZE) return AVIC_AVAQ_TRUNCATED_HEADER;
    if (get_u32(frame) != AVIC_AVAQ_MAGIC) return AVIC_AVAQ_BAD_MAGIC;
    if (get_u16(frame + 4) != AVIC_AVAQ_MAJOR || get_u16(frame + 6) > AVIC_AVAQ_MINOR)
        return AVIC_AVAQ_UNSUPPORTED_VERSION;
    if (get_u16(frame + 8) != AVIC_AVAQ_HEADER_SIZE) return AVIC_AVAQ_INVALID_HEADER_SIZE;
    if (!valid_kind(get_u16(frame + 10))) return AVIC_AVAQ_UNKNOWN_KIND;
    if (get_u32(frame + 12) != 0) return AVIC_AVAQ_UNSUPPORTED_FLAGS;
    payload_len = get_u32(frame + 16);
    if (payload_len > AVIC_AVAQ_MAX_PAYLOAD) return AVIC_AVAQ_PAYLOAD_TOO_LARGE;
    if (length != AVIC_AVAQ_HEADER_SIZE + (size_t)payload_len)
        return AVIC_AVAQ_LENGTH_MISMATCH;
    view->sequence = get_u64(frame + 20);
    view->correlation_id = get_u64(frame + 28);
    if (!view->sequence) return AVIC_AVAQ_ZERO_SEQUENCE;
    if (!view->correlation_id) return AVIC_AVAQ_ZERO_CORRELATION;
    view->kind = get_u16(frame + 10);
    view->flags = 0;
    view->payload_length = payload_len;
    view->payload = frame + AVIC_AVAQ_HEADER_SIZE;
    return AVIC_AVAQ_OK;
}

avic_avaq_status avic_avaq_read_frame(
    avic_avaq_read_fn read_fn, void *context, uint8_t *buffer, size_t capacity,
    avic_avaq_frame_view *view) {
    uint32_t payload_len;
    if (!read_fn || !buffer || !view) return AVIC_AVAQ_INVALID_ARGUMENT;
    if (capacity < AVIC_AVAQ_HEADER_SIZE) return AVIC_AVAQ_BUFFER_TOO_SMALL;
    if (read_fn(context, buffer, AVIC_AVAQ_HEADER_SIZE) != 1) return AVIC_AVAQ_IO_ERROR;
    if (get_u32(buffer) != AVIC_AVAQ_MAGIC) return AVIC_AVAQ_BAD_MAGIC;
    payload_len = get_u32(buffer + 16);
    if (payload_len > AVIC_AVAQ_MAX_PAYLOAD) return AVIC_AVAQ_PAYLOAD_TOO_LARGE;
    if (capacity < AVIC_AVAQ_HEADER_SIZE + (size_t)payload_len)
        return AVIC_AVAQ_BUFFER_TOO_SMALL;
    if (payload_len && read_fn(context, buffer + AVIC_AVAQ_HEADER_SIZE, payload_len) != 1)
        return AVIC_AVAQ_IO_ERROR;
    return avic_avaq_decode(buffer, AVIC_AVAQ_HEADER_SIZE + (size_t)payload_len, view);
}

avic_avaq_status avic_avaq_write_frame(
    avic_avaq_write_fn write_fn, void *context, const uint8_t *frame, size_t length) {
    avic_avaq_frame_view view;
    if (!write_fn || !frame) return AVIC_AVAQ_INVALID_ARGUMENT;
    avic_avaq_status status = avic_avaq_decode(frame, length, &view);
    if (status != AVIC_AVAQ_OK) return status;
    return write_fn(context, frame, length) == 1 ? AVIC_AVAQ_OK : AVIC_AVAQ_IO_ERROR;
}

const char *avic_avaq_status_string(avic_avaq_status status) {
    static const char *const names[] = {
        "ok", "invalid_argument", "buffer_too_small", "truncated_header",
        "bad_magic", "unsupported_version", "invalid_header_size", "unknown_kind",
        "unsupported_flags", "payload_too_large", "length_mismatch",
        "zero_sequence", "zero_correlation", "io_error", "io_timeout"
    };
    size_t i = (size_t)status;
    return i < sizeof(names) / sizeof(names[0]) ? names[i] : "unknown_status";
}
