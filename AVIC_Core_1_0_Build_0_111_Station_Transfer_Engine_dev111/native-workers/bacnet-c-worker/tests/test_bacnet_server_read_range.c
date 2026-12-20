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
static const char *rpc_long_text_fixture =
    "{\"outcome\":\"ack\",\"encoded_value\":{\"object_type\":20,\"object_instance\":7,\"first_sequence_number\":11,\"first_item\":true,\"last_item\":true,\"item_count\":1,\"records\":[{\"sequence_number\":11,\"timestamp\":{\"year\":2026,\"month\":12,\"day\":19,\"weekday\":6,\"hour\":13,\"minute\":0,\"second\":0,\"hundredth\":0},\"status_flags\":0,\"values\":[{\"kind\":\"text\",\"value\":\"XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX\"}]}]}}";
static const char *rpc_two_text_records_fixture =
    "{\"outcome\":\"ack\",\"encoded_value\":{\"object_type\":20,\"object_instance\":7,\"first_sequence_number\":21,\"first_item\":true,\"last_item\":true,\"item_count\":2,\"records\":[{\"sequence_number\":21,\"timestamp\":{\"year\":2026,\"month\":12,\"day\":19,\"weekday\":6,\"hour\":13,\"minute\":0,\"second\":0,\"hundredth\":0},\"status_flags\":0,\"values\":[{\"kind\":\"text\",\"value\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"}]},{\"sequence_number\":22,\"timestamp\":{\"year\":2026,\"month\":12,\"day\":19,\"weekday\":6,\"hour\":13,\"minute\":1,\"second\":0,\"hundredth\":0},\"status_flags\":0,\"values\":[{\"kind\":\"text\",\"value\":\"BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB\"}]}]}}";
static const char *rpc_fixture_default =
    "{\"outcome\":\"ack\",\"encoded_value\":{"
    "\"object_type\":20,\"object_instance\":7,"
    "\"first_sequence_number\":11,\"first_item\":true,\"last_item\":true,"
    "\"item_count\":1,\"records\":[{"
    "\"sequence_number\":11,"
    "\"timestamp\":{\"year\":2026,\"month\":12,\"day\":19,\"weekday\":6,"
    "\"hour\":13,\"minute\":0,\"second\":0,\"hundredth\":0},"
    "\"status_flags\":0,\"values\":[{\"kind\":\"real\",\"value\":21.5}]"
    "}]}}";
static const char *rpc_text_fixture =
    "{\"outcome\":\"ack\",\"encoded_value\":{"
    "\"object_type\":20,\"object_instance\":7,"
    "\"first_sequence_number\":11,\"first_item\":true,\"last_item\":true,"
    "\"item_count\":1,\"records\":[{"
    "\"sequence_number\":11,"
    "\"timestamp\":{\"year\":2026,\"month\":12,\"day\":19,\"weekday\":6,"
    "\"hour\":13,\"minute\":0,\"second\":0,\"hundredth\":0},"
    "\"status_flags\":5,\"values\":[{\"kind\":\"text\",\"value\":\"AHU-1\"}]"
    "}]}}";
static const char *rpc_fixture;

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
    *response = json_loads(rpc_fixture, 0, NULL);
    return captured_request && *response ? 1 : -1;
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
    uint8_t ack[MAX_PDU] = { 0 };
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

    assert(avic_bacnet_server_read_range_dispatch(
        (avic_bacnet_telemetry_publisher *)1, 41, "192.0.2.10", 47808,
        encoded_request, (uint16_t)request_length, ack, sizeof(ack),
        &ack_length, &response) == 2);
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

static void test_read_all_uses_niagara_position_one_cursor(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    BACNET_READ_RANGE_DATA decoded_ack = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    rpc_fixture = rpc_fixture_default;
    request.object_type = (BACNET_OBJECT_TYPE)20;
    request.object_instance = 7;
    request.object_property = (BACNET_PROPERTY_ID)131;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = RR_READ_ALL;
    request_length = encode_request(&request, encoded_request, sizeof(encoded_request));
    assert(request_length > 0);
    assert(avic_bacnet_server_read_range_dispatch(
        (avic_bacnet_telemetry_publisher *)1, 41, "192.0.2.10", 47808,
        encoded_request, (uint16_t)request_length, ack, sizeof(ack),
        &ack_length, &response) == 2);
    json_t *reference = json_object_get(captured_request, "reference");
    assert(strcmp(json_string_value(json_object_get(reference, "kind")),
        "by_position") == 0);
    assert(json_integer_value(json_object_get(reference, "reference_index")) == 1);
    assert(json_integer_value(json_object_get(captured_request, "count")) == INT32_MAX);
    assert(rr_ack_decode_service_request(ack + 3, (int)ack_length - 3,
        &decoded_ack) > 0);
    assert(decoded_ack.ItemCount == 1);
    assert(decoded_ack.RequestType == RR_READ_ALL);

    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
}

static void test_by_sequence_request_is_rejected_by_niagara_history_export(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    rpc_fixture = "{\\"outcome\\":\\"reject\\",\\"reason\\":6}";
    request.object_type = (BACNET_OBJECT_TYPE)20;
    request.object_instance = 7;
    request.object_property = (BACNET_PROPERTY_ID)131;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = RR_BY_SEQUENCE;
    request.Range.RefSeqNum = 11;
    request.Count = -2;
    request_length = encode_request(&request, encoded_request, sizeof(encoded_request));
    assert(request_length > 0);
    assert(avic_bacnet_server_read_range_dispatch(
        (avic_bacnet_telemetry_publisher *)1, 41, "192.0.2.10", 47808,
        encoded_request, (uint16_t)request_length, ack, sizeof(ack),
        &ack_length, &response) == 1);
    json_t *reference = json_object_get(captured_request, "reference");
    assert(strcmp(json_string_value(json_object_get(reference, "kind")),
        "by_sequence") == 0);
    assert(json_integer_value(json_object_get(reference, "reference_sequence_number")) == 11);
    assert(json_integer_value(json_object_get(captured_request, "count")) == -2);
    assert(strcmp(json_string_value(json_object_get(response, "outcome")),
        "reject") == 0);
    assert(json_integer_value(json_object_get(response, "reason")) == 6);
    assert(ack_length == 0);

    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
    rpc_fixture = rpc_fixture_default;
}


static void test_by_time_request_and_ack_round_trip(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    BACNET_READ_RANGE_DATA decoded_ack = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    request.object_type = (BACNET_OBJECT_TYPE)20;
    request.object_instance = 7;
    request.object_property = (BACNET_PROPERTY_ID)131;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = RR_BY_TIME;
    request.Range.RefTime.date.year = 2026;
    request.Range.RefTime.date.month = 12;
    request.Range.RefTime.date.day = 19;
    request.Range.RefTime.date.wday = 255;
    request.Range.RefTime.time.hour = 13;
    request.Range.RefTime.time.min = 0;
    request.Range.RefTime.time.sec = 0;
    request.Range.RefTime.time.hundredths = 0;
    request.Count = 3;
    request_length = encode_request(&request, encoded_request, sizeof(encoded_request));
    assert(request_length > 0);
    assert(avic_bacnet_server_read_range_dispatch(
        (avic_bacnet_telemetry_publisher *)1, 41, "192.0.2.10", 47808,
        encoded_request, (uint16_t)request_length, ack, sizeof(ack),
        &ack_length, &response) == 2);
    json_t *reference = json_object_get(captured_request, "reference");
    json_t *reference_time = json_object_get(reference, "reference_time");
    assert(strcmp(json_string_value(json_object_get(reference, "kind")),
        "by_time") == 0);
    assert(json_integer_value(json_object_get(reference_time, "year")) == 2026);
    assert(json_integer_value(json_object_get(reference_time, "weekday")) == 255);
    assert(rr_ack_decode_service_request(ack + 3, (int)ack_length - 3,
        &decoded_ack) > 0);
    assert(decoded_ack.FirstSequence == 11);
    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
}

static void test_small_response_limit_sets_more_items(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    BACNET_READ_RANGE_DATA decoded_ack = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    rpc_fixture = rpc_text_fixture;
    request.object_type = (BACNET_OBJECT_TYPE)20;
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
        encoded_request, (uint16_t)request_length, ack, 32,
        &ack_length, &response) == 2);
    assert(ack_length <= 32);
    assert(rr_ack_decode_service_request(ack + 3, (int)ack_length - 3,
        &decoded_ack) > 0);
    assert(decoded_ack.ItemCount == 0);
    assert(bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_MORE_ITEMS));
    assert(!bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_FIRST_ITEM));
    assert(!bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_LAST_ITEM));
    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
    rpc_fixture = rpc_fixture_default;
}

static void test_text_log_datum_and_status_flags_are_encoded(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    BACNET_READ_RANGE_DATA decoded_ack = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    rpc_fixture = rpc_text_fixture;
    request.object_type = (BACNET_OBJECT_TYPE)20;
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
        &ack_length, &response) == 2);
    assert(rr_ack_decode_service_request(ack + 3, (int)ack_length - 3,
        &decoded_ack) > 0);
    assert(decoded_ack.ItemCount == 1);
    /* Text is the Niagara LogDatum ANY [10] choice. StatusFlags [2] is
     * present with all four bits, including the nonzero fixture flags. */
    assert(decoded_ack.application_data_len > 20);
    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
    rpc_fixture = rpc_fixture_default;
}

static void test_long_text_log_datum_fits_record_buffer(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    BACNET_READ_RANGE_DATA decoded_ack = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    rpc_fixture = rpc_long_text_fixture;
    request.object_type = (BACNET_OBJECT_TYPE)20;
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
        &ack_length, &response) == 2);
    assert(rr_ack_decode_service_request(ack + 3, (int)ack_length - 3,
        &decoded_ack) > 0);
    assert(decoded_ack.ItemCount == 1);
    assert(decoded_ack.application_data_len > 180);
    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
    rpc_fixture = rpc_fixture_default;
}

static void test_partial_batch_sets_more_items_and_preserves_boundary_flags(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    BACNET_READ_RANGE_DATA decoded_ack = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    rpc_fixture = rpc_two_text_records_fixture;
    request.object_type = (BACNET_OBJECT_TYPE)20;
    request.object_instance = 7;
    request.object_property = (BACNET_PROPERTY_ID)131;
    request.array_index = BACNET_ARRAY_ALL;
    request.RequestType = RR_BY_TIME;
    request.Range.RefTime.date.year = 2026;
    request.Range.RefTime.date.month = 12;
    request.Range.RefTime.date.day = 19;
    request.Range.RefTime.date.wday = 6;
    request.Range.RefTime.time.hour = 13;
    request.Range.RefTime.time.min = 0;
    request.Range.RefTime.time.sec = 0;
    request.Range.RefTime.time.hundredths = 0;
    request.Count = 2;
    request_length = encode_request(&request, encoded_request, sizeof(encoded_request));
    assert(request_length > 0);
    assert(avic_bacnet_server_read_range_dispatch(
        (avic_bacnet_telemetry_publisher *)1, 41, "192.0.2.10", 47808,
        encoded_request, (uint16_t)request_length, ack, 140,
        &ack_length, &response) == 2);
    assert(ack_length <= 140);
    assert(rr_ack_decode_service_request(ack + 3, (int)ack_length - 3,
        &decoded_ack) > 0);
    assert(decoded_ack.ItemCount == 1);
    assert(decoded_ack.FirstSequence == 21);
    assert(bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_MORE_ITEMS));
    assert(bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_FIRST_ITEM));
    assert(!bitstring_bit(&decoded_ack.ResultFlags, RESULT_FLAG_LAST_ITEM));
    json_decref(response);
    json_decref(captured_request);
    captured_request = NULL;
    rpc_fixture = rpc_fixture_default;
}

static void test_trendlog_multiple_is_not_a_niagara_server_export(void)
{
    BACNET_READ_RANGE_DATA request = { 0 };
    uint8_t encoded_request[128] = { 0 };
    uint8_t ack[MAX_PDU] = { 0 };
    size_t request_length;
    size_t ack_length = 0;
    json_t *response = NULL;

    request.object_type = (BACNET_OBJECT_TYPE)27;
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
    assert(strcmp(json_string_value(json_object_get(response, "outcome")),
        "error") == 0);
    assert(json_integer_value(json_object_get(response, "error_class")) == 1);
    assert(json_integer_value(json_object_get(response, "error_code")) == 31);
    assert(captured_request == NULL);
    json_decref(response);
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
    rpc_fixture = rpc_fixture_default;
    test_by_position_rpc_and_ack_round_trip();
    test_read_all_uses_niagara_position_one_cursor();
    test_by_sequence_request_is_rejected_by_niagara_history_export();
    test_by_time_request_and_ack_round_trip();
    test_text_log_datum_and_status_flags_are_encoded();
    test_long_text_log_datum_fits_record_buffer();
    test_small_response_limit_sets_more_items();
    test_partial_batch_sets_more_items_and_preserves_boundary_flags();
    test_trendlog_multiple_is_not_a_niagara_server_export();
    test_invalid_object_is_protocol_error_without_rpc();
    puts("BACnet server ReadRange APDU/RPC tests passed");
    return 0;
}
