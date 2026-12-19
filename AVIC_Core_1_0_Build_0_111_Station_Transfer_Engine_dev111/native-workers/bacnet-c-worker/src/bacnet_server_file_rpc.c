#include "bacnet_server_file_rpc.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacdef.h"

static json_t *object_json(uint16_t object_type, uint32_t instance)
{
    return json_pack("{s:i,s:I}", "object_type", (int)object_type,
        "instance", (json_int_t)instance);
}

static json_t *decoded_read_request(const avic_bacnet_file_request_t *request)
{
    json_t *decoded = json_object();
    json_t *object = object_json(request->object_type, request->object_instance);
    if (!decoded || !object
        || json_object_set_new(decoded, "access", json_string("stream")) != 0
        || json_object_set_new(decoded, "object", object) != 0
        || json_object_set_new(decoded, "start_position",
            json_integer(request->start_position)) != 0
        || json_object_set_new(decoded, "requested_octet_count",
            json_integer((json_int_t)request->requested_octet_count)) != 0) {
        json_decref(decoded);
        return NULL;
    }
    return decoded;
}

static json_t *decoded_write_request(const avic_bacnet_file_request_t *request)
{
    json_t *decoded = json_object();
    json_t *object = object_json(request->object_type, request->object_instance);
    json_t *data = json_array();
    size_t i;
    if (!decoded || !object || !data) {
        json_decref(decoded);
        json_decref(object);
        json_decref(data);
        return NULL;
    }
    for (i = 0; i < request->file_data_length; ++i) {
        if (json_array_append_new(data,
                json_integer((json_int_t)request->file_data[i])) != 0) {
            json_decref(decoded);
            json_decref(object);
            json_decref(data);
            return NULL;
        }
    }
    if (json_object_set_new(decoded, "access", json_string("stream")) != 0
        || json_object_set_new(decoded, "object", object) != 0
        || json_object_set_new(decoded, "start_position",
            json_integer(request->start_position)) != 0
        || json_object_set_new(decoded, "file_data", data) != 0) {
        json_decref(decoded);
        return NULL;
    }
    return decoded;
}

static int encode_rust_ack(
    avic_bacnet_file_operation_t operation,
    uint8_t invoke_id,
    json_t *response,
    uint8_t *apdu,
    size_t capacity,
    size_t *length)
{
    json_t *outcome = json_object_get(response, "outcome");
    json_t *value = json_object_get(response, "encoded_value");
    json_t *position = json_object_get(value, "file_start_position");
    json_int_t start;
    if (!json_is_string(outcome) || strcmp(json_string_value(outcome), "ack") != 0)
        return 1;
    if (!json_is_object(value) || !json_is_integer(position))
        return 0;
    start = json_integer_value(position);
    if (start < 0 || start > INT32_MAX)
        return 0;
    if (operation == AVIC_BACNET_FILE_WRITE) {
        avic_bacnet_file_write_ack_t ack;
        ack.start_position = (uint32_t)start;
        return avic_bacnet_encode_atomic_write_file_ack(
            apdu, capacity, invoke_id, &ack, length) == AVIC_BACNET_FILE_ENCODE_OK ? 2 : 0;
    } else {
        json_t *data = json_object_get(value, "file_data");
        json_t *eof = json_object_get(value, "end_of_file");
        avic_bacnet_file_read_ack_t ack;
        uint8_t *bytes;
        size_t count, i;
        if (!json_is_array(data) || !json_is_boolean(eof))
            return 0;
        count = json_array_size(data);
        if (count > (size_t)MAX_NPDU - 32u)
            return 0;
        bytes = count ? (uint8_t *)malloc(count) : NULL;
        if (count && !bytes)
            return 0;
        for (i = 0; i < count; ++i) {
            json_t *item = json_array_get(data, i);
            json_int_t byte;
            if (!json_is_integer(item)) { free(bytes); return 0; }
            byte = json_integer_value(item);
            if (byte < 0 || byte > UINT8_MAX) { free(bytes); return 0; }
            bytes[i] = (uint8_t)byte;
        }
        ack.start_position = (uint32_t)start;
        ack.file_data = bytes;
        ack.file_data_length = count;
        ack.end_of_file = json_is_true(eof);
        int status = avic_bacnet_encode_atomic_read_file_ack(
            apdu, capacity, invoke_id, &ack, length);
        free(bytes);
        return status == AVIC_BACNET_FILE_ENCODE_OK ? 2 : 0;
    }
}

/* Keep malformed/unsupported Atomic File APDUs aligned with Niagara
 * FileHandler protocol errors instead of collapsing every decode failure
 * into REJECT-MISSING-REQUIRED-PARAMETER. */
static json_t *decode_error_response(avic_bacnet_file_decode_status_t status)
{
    switch (status) {
    case AVIC_BACNET_FILE_DECODE_INCONSISTENT_OBJECT_TYPE:
        return json_pack("{s:s,s:i,s:i}",
            "outcome", "error", "error_class", 1, "error_code", 31);
    case AVIC_BACNET_FILE_DECODE_ACCESS_METHOD_MISMATCH:
        return json_pack("{s:s,s:i,s:i}",
            "outcome", "error", "error_class", 5, "error_code", 10);
    case AVIC_BACNET_FILE_DECODE_INVALID_START_POSITION:
        return json_pack("{s:s,s:i,s:i}",
            "outcome", "error", "error_class", 5, "error_code", 11);
    case AVIC_BACNET_FILE_DECODE_TRANSFER_TOO_LARGE:
        return json_pack("{s:s,s:i}",
            "outcome", "reject", "reason", 6);
    case AVIC_BACNET_FILE_DECODE_INVALID_ENCODING:
        return json_pack("{s:s,s:i}",
            "outcome", "reject", "reason", 4);
    case AVIC_BACNET_FILE_DECODE_INVALID_ARGUMENT:
    case AVIC_BACNET_FILE_DECODE_OK:
    default:
        return json_pack("{s:s,s:i}", "outcome", "abort", "reason", 0);
    }
}

int avic_bacnet_server_file_rpc_dispatch(
    avic_bacnet_telemetry_publisher *publisher,
    uint8_t invoke_id,
    const char *source,
    uint16_t source_port,
    avic_bacnet_file_operation_t operation,
    const uint8_t *service_request,
    uint16_t service_length,
    uint8_t *ack_apdu,
    size_t ack_capacity,
    size_t *ack_length,
    json_t **rpc_response)
{
    avic_bacnet_file_request_t decoded;
    BACNET_ATOMIC_READ_FILE_DATA read_storage;
    BACNET_ATOMIC_WRITE_FILE_DATA write_storage;
    avic_bacnet_file_decode_status_t decode_status;
    json_t *payload = NULL;
    const char *service;
    int status;
    if (!publisher || !source || !service_request || !service_length
        || !ack_apdu || !ack_length || !rpc_response)
        return 0;
    *ack_length = 0;
    *rpc_response = NULL;
    memset(&decoded, 0, sizeof(decoded));
    if (operation == AVIC_BACNET_FILE_READ) {
        decode_status = avic_bacnet_decode_atomic_read_file(
            service_request, service_length, &read_storage, &decoded);
        service = "atomic_read_file";
        if (decode_status == AVIC_BACNET_FILE_DECODE_OK)
            payload = decoded_read_request(&decoded);
    } else if (operation == AVIC_BACNET_FILE_WRITE) {
        decode_status = avic_bacnet_decode_atomic_write_file(
            service_request, service_length, &write_storage, &decoded);
        service = "atomic_write_file";
        if (decode_status == AVIC_BACNET_FILE_DECODE_OK)
            payload = decoded_write_request(&decoded);
    } else {
        return 0;
    }
    if (decode_status != AVIC_BACNET_FILE_DECODE_OK) {
        *rpc_response = decode_error_response(decode_status);
        return *rpc_response ? 1 : 0;
    }
    if (!payload)
        return 0;
    status = avic_bacnet_server_rpc_call(
        publisher, invoke_id, source, source_port, service, payload, rpc_response);
    json_decref(payload);
    if (status != 1 || !json_is_object(*rpc_response)) {
        json_decref(*rpc_response);
        *rpc_response = NULL;
        return 0;
    }
    status = encode_rust_ack(operation, invoke_id, *rpc_response,
        ack_apdu, ack_capacity, ack_length);
    if (status == 0) {
        json_decref(*rpc_response);
        *rpc_response = NULL;
    }
    return status;
}
