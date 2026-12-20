#include "bacnet_server_read_range.h"

#include <float.h>
#include <limits.h>
#include <math.h>
#include <string.h>

#include "bacnet/bacapp.h"
#include "bacnet/bacdcode.h"
#include "bacnet/bacdef.h"
#include "bacnet/bacenum.h"
#include "bacnet/bacstr.h"
#include "bacnet/datetime.h"
#include "bacnet/readrange.h"

#define AVIC_BACNET_PROP_LOG_BUFFER 131u
#define AVIC_BACNET_TREND_LOG_OBJECT 20u
#define AVIC_BACNET_TREND_LOG_MULTIPLE_OBJECT 27u

static json_t *read_range_decode_error(int error_class, int error_code)
{
    return json_pack("{s:s,s:i,s:i}",
        "outcome", "error", "error_class", error_class, "error_code", error_code);
}

static json_t *read_range_request_json(const BACNET_READ_RANGE_DATA *data)
{
    json_t *request = NULL;
    json_t *reference = NULL;
    if (!data) return NULL;
    switch (data->RequestType) {
    case RR_BY_POSITION:
        reference = json_pack("{s:s,s:I}", "kind", "by_position",
            "reference_index", (json_int_t)data->Range.RefIndex);
        break;
    case RR_BY_SEQUENCE:
        reference = json_pack("{s:s,s:I}", "kind", "by_sequence",
            "reference_sequence_number", (json_int_t)data->Range.RefSeqNum);
        break;
    case RR_BY_TIME: {
        const BACNET_DATE_TIME *value = &data->Range.RefTime;
        reference = json_pack("{s:s,s:{s:i,s:i,s:i,s:i,s:i,s:i,s:i,s:i}}",
            "kind", "by_time",
            "reference_time",
            "year", (int)value->date.year,
            "month", (int)value->date.month,
            "day", (int)value->date.day,
            "weekday", (int)value->date.wday,
            "hour", (int)value->time.hour,
            "minute", (int)value->time.min,
            "second", (int)value->time.sec,
            "hundredth", (int)value->time.hundredths);
        break;
    }
    case RR_READ_ALL:
        reference = json_pack("{s:s,s:I}", "kind", "by_position",
            "reference_index", (json_int_t)1);
        break;
    default:
        return NULL;
    }
    if (!reference) return NULL;
    request = json_pack("{s:i,s:I,s:o,s:i}",
        "object_type", (int)data->object_type,
        "object_instance", (json_int_t)data->object_instance,
        "reference", reference,
        "count", data->RequestType == RR_READ_ALL ? INT32_MAX : data->Count);
    return request;
}

static int encode_log_record(
    uint8_t *apdu,
    size_t capacity,
    const json_t *record,
    size_t *encoded_length)
{
    json_t *timestamp = json_object_get((json_t *)record, "timestamp");
    json_t *values = json_object_get((json_t *)record, "values");
    json_t *status = json_object_get((json_t *)record, "status_flags");
    json_t *year = timestamp ? json_object_get(timestamp, "year") : NULL;
    json_t *month = timestamp ? json_object_get(timestamp, "month") : NULL;
    json_t *day = timestamp ? json_object_get(timestamp, "day") : NULL;
    json_t *weekday = timestamp ? json_object_get(timestamp, "weekday") : NULL;
    json_t *hour = timestamp ? json_object_get(timestamp, "hour") : NULL;
    json_t *minute = timestamp ? json_object_get(timestamp, "minute") : NULL;
    json_t *second = timestamp ? json_object_get(timestamp, "second") : NULL;
    json_t *hundredth = timestamp ? json_object_get(timestamp, "hundredth") : NULL;
    BACNET_DATE_TIME date_time = { 0 };
    BACNET_BIT_STRING status_bits;
    json_t *datum;
    json_t *datum_kind;
    const char *datum_type;
    json_t *datum_value;
    BACNET_CHARACTER_STRING text_value;
    int length = 0;
    json_int_t status_value;

    if (!apdu || !record || !encoded_length || !json_is_object(timestamp) ||
        !json_is_integer(year) || !json_is_integer(month) ||
        !json_is_integer(day) || !json_is_integer(weekday) ||
        !json_is_integer(hour) || !json_is_integer(minute) ||
        !json_is_integer(second) || !json_is_integer(hundredth) ||
        !json_is_array(values) || json_array_size(values) != 1u ||
        !json_is_integer(status)) {
        return 0;
    }
    if (json_integer_value(year) < 1900 || json_integer_value(year) > 2154 ||
        json_integer_value(month) < 1 || json_integer_value(month) > 12 ||
        json_integer_value(day) < 1 || json_integer_value(day) > 31 ||
        (json_integer_value(weekday) != 255 &&
            (json_integer_value(weekday) < 1 || json_integer_value(weekday) > 7)) ||
        json_integer_value(hour) < 0 || json_integer_value(hour) > 23 ||
        json_integer_value(minute) < 0 || json_integer_value(minute) > 59 ||
        json_integer_value(second) < 0 || json_integer_value(second) > 59 ||
        json_integer_value(hundredth) < 0 || json_integer_value(hundredth) > 99) {
        return 0;
    }
    status_value = json_integer_value(status);
    if (status_value < 0 || status_value > 15) return 0;
    date_time.date.year = (uint16_t)json_integer_value(year);
    date_time.date.month = (uint8_t)json_integer_value(month);
    date_time.date.day = (uint8_t)json_integer_value(day);
    date_time.date.wday = (uint8_t)json_integer_value(weekday);
    date_time.time.hour = (uint8_t)json_integer_value(hour);
    date_time.time.min = (uint8_t)json_integer_value(minute);
    date_time.time.sec = (uint8_t)json_integer_value(second);
    date_time.time.hundredths = (uint8_t)json_integer_value(hundredth);

    datum = json_array_get(values, 0);
    if (!json_is_object(datum) || json_object_size(datum) != 2u) return 0;
    datum_kind = json_object_get(datum, "kind");
    datum_value = json_object_get(datum, "value");
    if (!json_is_string(datum_kind) || !datum_value) return 0;
    datum_type = json_string_value(datum_kind);

    length += bacapp_encode_context_datetime(apdu + length, 0, &date_time);
    length += encode_opening_tag(apdu + length, 1);
    if (strcmp(datum_type, "null") == 0 && json_is_null(datum_value)) {
        length += encode_context_null(apdu + length, 7);
    } else if (strcmp(datum_type, "boolean") == 0 &&
        json_is_boolean(datum_value)) {
        length += encode_context_boolean(apdu + length, 1,
            json_is_true(datum_value));
    } else if (strcmp(datum_type, "real") == 0 &&
        json_is_number(datum_value)) {
        double value = json_number_value(datum_value);
        if (!isfinite(value) || value > FLT_MAX || value < -FLT_MAX) return 0;
        length += encode_context_real(apdu + length, 2, (float)value);
    } else if (strcmp(datum_type, "enumerated") == 0 &&
        json_is_integer(datum_value)) {
        json_int_t value = json_integer_value(datum_value);
        if (value < 0 || (uint64_t)value > UINT32_MAX) return 0;
        length += encode_context_enumerated(apdu + length, 3, (uint32_t)value);
    } else if (strcmp(datum_type, "unsigned") == 0 &&
        json_is_integer(datum_value)) {
        json_int_t value = json_integer_value(datum_value);
        if (value < 0 || (uint64_t)value > UINT32_MAX) return 0;
        length += encode_context_unsigned(apdu + length, 4, (uint32_t)value);
    } else if (strcmp(datum_type, "signed") == 0 &&
        json_is_integer(datum_value)) {
        json_int_t value = json_integer_value(datum_value);
        if (value < INT32_MIN || value > INT32_MAX) return 0;
        length += encode_context_signed(apdu + length, 5, (int32_t)value);
    } else if (strcmp(datum_type, "text") == 0 && json_is_string(datum_value)) {
        size_t text_length = json_string_length(datum_value);
        const char *text = json_string_value(datum_value);
        if (text_length > 1024u || memchr(text, '\0', text_length) != NULL ||
            !characterstring_init(&text_value, CHARACTER_UTF8, text, text_length)) {
            return 0;
        }
        length += encode_opening_tag(apdu + length, 10);
        length += encode_application_character_string(apdu + length, &text_value);
        length += encode_closing_tag(apdu + length, 10);
    } else {
        return 0;
    }
    length += encode_closing_tag(apdu + length, 1);
    bitstring_init(&status_bits);
    bitstring_set_bits_used(&status_bits, 1, 4);
    bitstring_set_octet(&status_bits, 0, (uint8_t)status_value);
    length += encode_context_bitstring(apdu + length, 2, &status_bits);
    if (length <= 0 || (size_t)length > capacity) return 0;
    *encoded_length = (size_t)length;
    return 1;
}

static int encode_read_range_ack(
    const BACNET_READ_RANGE_DATA *request,
    const json_t *response,
    uint8_t invoke_id,
    uint8_t *apdu,
    size_t capacity,
    size_t *encoded_length)
{
    json_t *value = json_object_get((json_t *)response, "encoded_value");
    json_t *records = value ? json_object_get(value, "records") : NULL;
    json_t *object_type = value ? json_object_get(value, "object_type") : NULL;
    json_t *instance = value ? json_object_get(value, "object_instance") : NULL;
    json_t *first_sequence = value ?
        json_object_get(value, "first_sequence_number") : NULL;
    json_t *first_item = value ? json_object_get(value, "first_item") : NULL;
    json_t *last_item = value ? json_object_get(value, "last_item") : NULL;
    uint8_t application_data[MAX_APDU - 17] = { 0 };
    size_t application_length = 0;
    size_t record_count;
    size_t application_capacity;
    size_t application_overhead;
    size_t i;
    BACNET_READ_RANGE_DATA ack = { 0 };
    uint8_t encoded[MAX_PDU];
    int length;

    if (!request || !json_is_object(value) || !json_is_array(records) ||
        !json_is_integer(object_type) || !json_is_integer(instance) ||
        !json_is_boolean(first_item) || !json_is_boolean(last_item) ||
        json_integer_value(object_type) != (json_int_t)request->object_type ||
        json_integer_value(instance) != (json_int_t)request->object_instance) {
        return 0;
    }
    record_count = json_array_size(records);
    /* Niagara BBacnetNiagaraHistoryDescriptor.readRange reserves 17 bytes
     * for ByPosition/ReadAll and another 5 for ByTime. BySequence is rejected
     * by the local-history export descriptor before ACK encoding. */
    application_overhead =
        (request->RequestType == RR_BY_TIME || request->RequestType == RR_BY_SEQUENCE)
            ? 22u : 17u;
    application_capacity = capacity > application_overhead
        ? capacity - application_overhead : 0u;
    if (application_capacity > sizeof(application_data)) {
        application_capacity = sizeof(application_data);
    }
    ack.object_type = request->object_type;
    ack.object_instance = request->object_instance;
    ack.object_property = request->object_property;
    ack.array_index = request->array_index;
    ack.RequestType = request->RequestType;
    bitstring_init(&ack.ResultFlags);
    bitstring_set_bits_used(&ack.ResultFlags, 1, 3);
    if (record_count > 0u && json_is_true(first_item)) {
        bitstring_set_bit(&ack.ResultFlags, RESULT_FLAG_FIRST_ITEM, true);
    }
    if (record_count > 0u && json_is_true(last_item)) {
        bitstring_set_bit(&ack.ResultFlags, RESULT_FLAG_LAST_ITEM, true);
    }

    for (i = 0; i < record_count; ++i) {
        uint8_t record_buffer[MAX_APDU];
        size_t record_length = 0;
        if (!encode_log_record(record_buffer, sizeof(record_buffer),
                json_array_get(records, i), &record_length)) {
            return 0;
        }
        if (record_length > application_capacity - application_length) {
            bitstring_set_bit(&ack.ResultFlags, RESULT_FLAG_MORE_ITEMS, true);
            break;
        }
        memcpy(application_data + application_length, record_buffer, record_length);
        application_length += record_length;
        ack.ItemCount++;
    }
    if (ack.ItemCount < record_count) {
        bitstring_set_bit(&ack.ResultFlags, RESULT_FLAG_MORE_ITEMS, true);
        bitstring_set_bit(&ack.ResultFlags, RESULT_FLAG_LAST_ITEM, false);
    }
    if (ack.ItemCount == 0u) {
        bitstring_set_bit(&ack.ResultFlags, RESULT_FLAG_FIRST_ITEM, false);
        bitstring_set_bit(&ack.ResultFlags, RESULT_FLAG_LAST_ITEM, false);
    }
    ack.application_data = application_data;
    ack.application_data_len = (int)application_length;
    if (ack.ItemCount > 0u && request->RequestType != RR_BY_POSITION &&
        request->RequestType != RR_READ_ALL) {
        json_t *first_record = json_array_get(records, 0);
        json_t *sequence = first_record ?
            json_object_get(first_record, "sequence_number") : NULL;
        json_int_t sequence_value;
        if (json_is_integer(first_sequence)) {
            sequence_value = json_integer_value(first_sequence);
        } else if (json_is_integer(sequence)) {
            sequence_value = json_integer_value(sequence);
        } else {
            return 0;
        }
        if (sequence_value < 0 || (uint64_t)sequence_value > UINT32_MAX) return 0;
        ack.FirstSequence = (uint32_t)sequence_value;
    }
    length = rr_ack_encode_apdu(encoded, invoke_id, &ack);
    if (length <= 0 || (size_t)length > sizeof(encoded)) return 0;
    if ((size_t)length > capacity) return 0;
    memcpy(apdu, encoded, (size_t)length);
    *encoded_length = (size_t)length;
    return 1;
}

int avic_bacnet_server_read_range_dispatch(
    avic_bacnet_telemetry_publisher *publisher,
    uint8_t invoke_id,
    const char *source,
    uint16_t source_port,
    const uint8_t *service_request,
    uint16_t service_length,
    uint8_t *ack_apdu,
    size_t ack_capacity,
    size_t *ack_length,
    json_t **rpc_response)
{
    BACNET_READ_RANGE_DATA decoded = { 0 };
    int decoded_length;
    json_t *payload = NULL;
    json_t *outcome;

    if (!publisher || !source || source_port == 0 || !service_request ||
        service_length == 0 || !ack_apdu || !ack_length || !rpc_response) {
        return 0;
    }
    *ack_length = 0;
    *rpc_response = NULL;
    decoded_length = rr_decode_service_request(service_request, service_length, &decoded);
    if (decoded_length == BACNET_STATUS_REJECT) {
        *rpc_response = json_pack("{s:s,s:i}", "outcome", "reject", "reason", 4);
        return *rpc_response ? 1 : 0;
    }
    if (decoded_length < 0) {
        *rpc_response = json_pack("{s:s,s:i}", "outcome", "abort", "reason", 0);
        return *rpc_response ? 1 : 0;
    }
    if (decoded.object_type == AVIC_BACNET_TREND_LOG_MULTIPLE_OBJECT) {
        /* Niagara's local Log Export manager publishes single TrendLog
         * descriptors only; TrendLogMultiple is a remote-import model. */
        *rpc_response = read_range_decode_error(1, 31);
        return *rpc_response ? 1 : 0;
    }
    if (decoded.object_type != AVIC_BACNET_TREND_LOG_OBJECT) {
        *rpc_response = read_range_decode_error(1, 31);
        return *rpc_response ? 1 : 0;
    }
    if (decoded.object_property != AVIC_BACNET_PROP_LOG_BUFFER) {
        *rpc_response = read_range_decode_error(2, 50);
        return *rpc_response ? 1 : 0;
    }
    if (decoded.array_index != BACNET_ARRAY_ALL) {
        *rpc_response = read_range_decode_error(2, 50);
        return *rpc_response ? 1 : 0;
    }
    payload = read_range_request_json(&decoded);
    if (!payload) return 0;
    int status = avic_bacnet_server_rpc_call(
        publisher, invoke_id, source, source_port, "read_range", payload, rpc_response);
    json_decref(payload);
    if (status != 1 || !json_is_object(*rpc_response)) {
        json_decref(*rpc_response);
        *rpc_response = NULL;
        return 0;
    }
    outcome = json_object_get(*rpc_response, "outcome");
    if (json_is_string(outcome) &&
        strcmp(json_string_value(outcome), "ack") == 0) {
        if (!encode_read_range_ack(&decoded, *rpc_response, invoke_id,
                ack_apdu, ack_capacity, ack_length)) {
            json_decref(*rpc_response);
            *rpc_response = NULL;
            return 0;
        }
        return 2;
    }
    return 1;
}
