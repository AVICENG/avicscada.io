#include "bacnet_server_read_range.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "bacnet/bacdef.h"
#include "bacnet/readrange.h"

static json_t *captured_request;

int avic_bacnet_server_rpc_call(
    avic_bacnet_telemetry_publisher *publisher,
    uint8_t invoke_id,
    const char *source,
    uint16_t source_port,
    const char *service,
    const json_t *decoded_request,
    json_t **response)
{
    (void)publisher;
    assert(invoke_id == 41);
    assert(strcmp(source, "192.0.2.10") == 0);
    assert(source_port == 47808);
    assert(strcmp(service, "read_range") == 0);
    captured_request = json_deep_copy((json_t *)decoded_request);
    json_t *timestamp = json_pack("{s:i,s:i,s:i,s:i,s:i,s:i,s:i,s:i}",
        "year", 2026, "month", 12, "day", 19, "weekday", 6,
        "hour", 13, "minute", 0, "second", 0, "hundredth", 0);
    json_t *datum = json_pack("{s:f}", "Real", 21.5);
    json_t *values = json_array();
    json_t *record = json_object();
    json_t *records = json_array();
    json_t *encoded_value = json_object();
    *response = json_object();
    if (!timestamp || !datum || !values || !record || !records ||
        !encoded_value || !*response ||
        json_array_append_new(values, datum) != 0 ||
        json_object_set_new(record, "sequence_number", json_integer(11)) != 0 ||
        json_object_set_new(record, "timestamp", timestamp) != 0 ||
        json_object_set_new(record, "status_flags", json_integer(0)) != 0 ||
        json_object_set_new(record, "values", values) != 0 ||
        json_array_append_new(records, record) != 0 ||
        json_object_set_new(encoded_value, "object_type", json_integer(20)) != 0 ||
        json_object_set_new(encoded_value, "object_instance", json_integer(7)) != 0 ||
        json_object_set_new(encoded_value, "first_sequence_number", json_integer(11)) != 0 ||
        json_object_set_new(encoded_value, "first_item", json_true()) != 0 ||
        json_object_set_new(encoded_value, "last_item", json_true()) != 0 ||
        json_object_set_new(encoded_value, "item_count", json_integer(1)) != 0 ||
        json_object_set_new(encoded_value, "records", records) != 0 ||
        json_object_set_new(*response, "outcome", json_string("ack")) != 0 ||
        json_object_set_new(*response, "encoded_value", encoded_value) != 0) {
        json_decref(timestamp);
        json_decref(datum);
        json_decref(values);
        json_decref(record);
        json_decref(records);
        json_decref(encoded_value);
        json_decref(*response);
        *response = NULL;
        return -1;
    }
    return captured_request ? 1 : -1;
}

static size_t encode_request(
    BACNET_READ_RANGE_DATA *data, uint8_t *buffer, size_t capacity)
{
    return read_range_request_encode(buffer, capacity, data);
}

static void test_by_position_rpc_and_ack_round_trip(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    BACNET_READ_RANGE_DATA decoded_ack = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_NPDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    request.object_type = (BACNET_OBJECT_TYPE)20;
    request.object_instance = 7;
    request.object_property = (BACNET_PROPERTY_ID)131;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = RR_BY_POSITION;
    request.Range.RefIndex = 2;
    request.Count = 3;
    request_length = encode_request(&request, encoded_request, sizeof(encoded_request));
    assert(request_length > 0);

    int dispatch_result = avic_bacnet_server_read_range_dispatch(
        (avic_bacnet_telemetry_publisher *)1, 41, "192.0.2.10", 47808,
        encoded_request, (uint16_t)request_length, ack, sizeof(ack),
        &ack_length, &response);
    fprintf(stderr, "ReadRange dispatch=%d captured=%s response=%s ack=%zu\\n",
        dispatch_result,
        captured_request ? json_dumps(captured_request, JSON_COMPACT) : "(null)",
        response ? json_dumps(response, JSON_COMPACT) : "(null)", ack_length);
    assert(dispatch_result == 2);
    assert(ack_length > 3);
    assert(json_is_object(captured_request));
    json_t *reference = json_object_get(captured_request, "reference");
    assert(json_is_string(json_object_get(reference, "kind")));
    assert(strcmp(json_string_value(json_object_get(reference, "kind")),
        "by_position") == 0);
    assert(json_integer_value(json_object_get(reference, "reference_index")) == 2);
    assert(json_integer_value(json_object_get(captured_request, "count")) == 3);

    assert(rr_ack_decode_service_request(ack + 3, (int)ack_length - 3,
        &decoded_ack) > 0);
    assert(decoded_ack.object_type == (BACNET_OBJECT_TYPE)20);
    assert(decoded_ack.object_instance == 7);
    assert(decoded_ack.ItemCount == 1);
    assert(decoded_ack.FirstSequence == 0);
    assert(bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_FIRST_ITEM));
    assert(bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_LAST_ITEM));
    assert(!bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_MORE_ITEMS));

    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
}

static void test_invalid_object_is_protocol_error_without_rpc(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_NPDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    request.object_type = OBJECT_FILE;
    request.object_instance = 7;
    request.object_property = (BACNET_PROPERTY_ID)131;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = RR_BY_POSITION;
    request.Range.RefIndex = 1;
    request.Count = 1;
    request_length = encode_request(&request, encoded_request, sizeof(encoded_request));
    assert(request_length > 0);
    assert(avic_bacnet_server_read_range_dispatch(
        (avic_bacnet_telemetry_publisher *)1, 41, "192.0.2.10", 47808,
        encoded_request, (uint16_t)request_length, ack, sizeof(ack),
        &ack_length, &response) == 1);
    assert(json_is_object(response));
    assert(strcmp(json_string_value(json_object_get(response, "outcome")),
        "error") == 0);
    assert(json_integer_value(json_object_get(response, "error_class")) == 1);
    assert(json_integer_value(json_object_get(response, "error_code")) == 31);
    assert(captured_request == NULL);
    json_decref(response);
}

int main(void)
{
    test_by_position_rpc_and_ack_round_trip();
    test_invalid_object_is_protocol_error_without_rpc();
    puts("BACnet server ReadRange APDU/RPC tests passed");
    return 0;
}
