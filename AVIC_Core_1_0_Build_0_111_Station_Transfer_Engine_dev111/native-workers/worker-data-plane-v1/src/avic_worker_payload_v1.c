#include "avic_worker_payload_v1.h"
#include "avic_worker_data_v1.h"

#include <math.h>
#include <string.h>

#define AVTP_MAX_BYTES ((size_t)AVIC_WORKER_MAX_PAYLOAD_BYTES)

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
    for (size_t i = 0; i < 8; ++i) {
        out[i] = (uint8_t)(value >> (56u - (unsigned)(i * 8u)));
    }
}

static int valid_point_id(const char *value, size_t *length) {
    if (!value || !*value) return 0;
    size_t count = 0;
    while (value[count] != '\0') {
        const unsigned char c = (unsigned char)value[count];
        if (count >= AVIC_WORKER_POINT_ID_MAX_BYTES) return 0;
        if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')
              || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == ':' || c == '-')) {
            return 0;
        }
        ++count;
    }
    if (length) *length = count;
    return 1;
}

static int valid_utf8(const uint8_t *text, size_t length) {
    size_t i = 0;
    while (i < length) {
        const uint8_t first = text[i];
        if (first == 0) return 0;
        if (first <= 0x7f) {
            ++i;
            continue;
        }
        if (first >= 0xc2 && first <= 0xdf) {
            if (i + 1 >= length || (text[i + 1] & 0xc0) != 0x80) return 0;
            i += 2;
            continue;
        }
        if (first >= 0xe0 && first <= 0xef) {
            if (i + 2 >= length) return 0;
            const uint8_t second = text[i + 1];
            const uint8_t third = text[i + 2];
            if ((second & 0xc0) != 0x80 || (third & 0xc0) != 0x80) return 0;
            if (first == 0xe0 && second < 0xa0) return 0;
            if (first == 0xed && second >= 0xa0) return 0;
            i += 3;
            continue;
        }
        if (first >= 0xf0 && first <= 0xf4) {
            if (i + 3 >= length) return 0;
            const uint8_t second = text[i + 1];
            if ((second & 0xc0) != 0x80 || (text[i + 2] & 0xc0) != 0x80
                || (text[i + 3] & 0xc0) != 0x80) return 0;
            if (first == 0xf0 && second < 0x90) return 0;
            if (first == 0xf4 && second >= 0x90) return 0;
            i += 4;
            continue;
        }
        return 0;
    }
    return 1;
}

static avic_worker_payload_status item_value_length(
    const avic_worker_telemetry_item *item, uint32_t *length) {
    if (item->value_type > AVIC_WORKER_VALUE_UTF8) {
        return AVIC_WORKER_PAYLOAD_INVALID_VALUE_TYPE;
    }
    switch (item->value_type) {
        case AVIC_WORKER_VALUE_NULL:
            *length = 0;
            return AVIC_WORKER_PAYLOAD_OK;
        case AVIC_WORKER_VALUE_BOOL:
            if (item->value.boolean_value > 1) return AVIC_WORKER_PAYLOAD_INVALID_VALUE;
            *length = 1;
            return AVIC_WORKER_PAYLOAD_OK;
        case AVIC_WORKER_VALUE_I64:
        case AVIC_WORKER_VALUE_U64:
        case AVIC_WORKER_VALUE_F64:
            if (item->value_type == AVIC_WORKER_VALUE_F64
                && !isfinite(item->value.real_value)) {
                return AVIC_WORKER_PAYLOAD_INVALID_VALUE;
            }
            *length = 8;
            return AVIC_WORKER_PAYLOAD_OK;
        case AVIC_WORKER_VALUE_UTF8:
            if (item->value.text_value.length > AVIC_WORKER_TEXT_MAX_BYTES
                || (item->value.text_value.length > 0 && !item->value.text_value.bytes)) {
                return AVIC_WORKER_PAYLOAD_INVALID_VALUE;
            }
            if (!valid_utf8(item->value.text_value.bytes, item->value.text_value.length)) {
                return AVIC_WORKER_PAYLOAD_INVALID_UTF8;
            }
            *length = item->value.text_value.length;
            return AVIC_WORKER_PAYLOAD_OK;
        default:
            return AVIC_WORKER_PAYLOAD_INVALID_VALUE_TYPE;
    }
}

static void encode_item_value(
    const avic_worker_telemetry_item *item, uint8_t *out, uint32_t length) {
    uint64_t bits = 0;
    switch (item->value_type) {
        case AVIC_WORKER_VALUE_NULL:
            break;
        case AVIC_WORKER_VALUE_BOOL:
            out[0] = item->value.boolean_value;
            break;
        case AVIC_WORKER_VALUE_I64:
            bits = (uint64_t)item->value.signed_value;
            put_u64(out, bits);
            break;
        case AVIC_WORKER_VALUE_U64:
            put_u64(out, item->value.unsigned_value);
            break;
        case AVIC_WORKER_VALUE_F64:
            memcpy(&bits, &item->value.real_value, sizeof(bits));
            put_u64(out, bits);
            break;
        case AVIC_WORKER_VALUE_UTF8:
            if (length) memcpy(out, item->value.text_value.bytes, length);
            break;
        default:
            break;
    }
}

avic_worker_payload_status avic_worker_telemetry_batch_encode(
    const avic_worker_telemetry_item *items,
    size_t item_count,
    uint8_t *output,
    size_t output_capacity,
    size_t *written) {
    if (written) *written = 0;
    if (!items || !output || !written) return AVIC_WORKER_PAYLOAD_INVALID_ARGUMENT;
    if (item_count == 0 || item_count > AVIC_WORKER_TELEMETRY_MAX_ITEMS
        || item_count > UINT16_MAX) {
        return AVIC_WORKER_PAYLOAD_INVALID_ITEM_COUNT;
    }

    size_t total = AVIC_WORKER_TELEMETRY_HEADER_SIZE;
    for (size_t i = 0; i < item_count; ++i) {
        const avic_worker_telemetry_item *item = &items[i];
        size_t point_id_length = 0;
        uint32_t value_length = 0;
        if (!valid_point_id(item->point_id, &point_id_length)) {
            return AVIC_WORKER_PAYLOAD_INVALID_POINT_ID;
        }
        if (item->quality > AVIC_WORKER_QUALITY_COMM_LOST) {
            return AVIC_WORKER_PAYLOAD_INVALID_QUALITY;
        }
        if (item->sequence == 0) return AVIC_WORKER_PAYLOAD_INVALID_SEQUENCE;
        const avic_worker_payload_status status = item_value_length(item, &value_length);
        if (status != AVIC_WORKER_PAYLOAD_OK) return status;
        const size_t item_size = AVIC_WORKER_TELEMETRY_ITEM_HEADER_SIZE
            + point_id_length + (size_t)value_length;
        if (item_size > AVTP_MAX_BYTES || total > AVTP_MAX_BYTES - item_size) {
            return AVIC_WORKER_PAYLOAD_TOO_LARGE;
        }
        total += item_size;
    }
    if (total > output_capacity) return AVIC_WORKER_PAYLOAD_BUFFER_TOO_SMALL;

    put_u32(output, AVIC_WORKER_TELEMETRY_MAGIC);
    put_u16(output + 4, AVIC_WORKER_TELEMETRY_SCHEMA_VERSION);
    put_u16(output + 6, (uint16_t)item_count);

    size_t cursor = AVIC_WORKER_TELEMETRY_HEADER_SIZE;
    for (size_t i = 0; i < item_count; ++i) {
        const avic_worker_telemetry_item *item = &items[i];
        const size_t point_id_length = strlen(item->point_id);
        uint32_t value_length = 0;
        (void)item_value_length(item, &value_length);

        put_u16(output + cursor, (uint16_t)point_id_length);
        output[cursor + 2] = item->value_type;
        output[cursor + 3] = item->quality;
        put_u16(output + cursor + 4, 0);
        put_u64(output + cursor + 6, item->sequence);
        put_u64(output + cursor + 14, item->source_timestamp_ns);
        put_u32(output + cursor + 22, item->status_flags);
        put_u32(output + cursor + 26, value_length);
        cursor += AVIC_WORKER_TELEMETRY_ITEM_HEADER_SIZE;

        memcpy(output + cursor, item->point_id, point_id_length);
        cursor += point_id_length;
        encode_item_value(item, output + cursor, value_length);
        cursor += value_length;
    }
    *written = total;
    return AVIC_WORKER_PAYLOAD_OK;
}

const char *avic_worker_payload_status_string(avic_worker_payload_status status) {
    static const char *const names[] = {
        "ok", "invalid_argument", "buffer_too_small", "invalid_item_count",
        "invalid_point_id", "invalid_value_type", "invalid_value", "invalid_quality",
        "invalid_sequence", "invalid_utf8", "too_large"
    };
    const size_t index = (size_t)status;
    return index < sizeof(names) / sizeof(names[0]) ? names[index] : "unknown_status";
}
