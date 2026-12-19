#include "bacnet_server_file_service.h"

#include <stdio.h>
#include <string.h>

#include "bacnet_server_file_rpc.h"
#include "bacnet_server_read_range.h"
#include "bacnet/basic/service/h_apdu.h"
#include "bacnet/abort.h"
#include "bacnet/bacerror.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/npdu.h"
#include "bacnet/reject.h"

static avic_bacnet_telemetry_publisher *active_publisher;

void avic_bacnet_server_file_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher)
{
    active_publisher = publisher;
}

static int source_endpoint(
    const BACNET_ADDRESS *source, char address[16], uint16_t *port)
{
    if (!source || !address || !port || source->mac_len != 6u)
        return 0;
    if (snprintf(address, 16, "%u.%u.%u.%u",
            (unsigned)source->mac[0], (unsigned)source->mac[1],
            (unsigned)source->mac[2], (unsigned)source->mac[3]) <= 0)
        return 0;
    *port = (uint16_t)(((uint16_t)source->mac[4] << 8) | source->mac[5]);
    return *port != 0;
}

static int send_response(
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data,
    uint8_t service_choice,
    const uint8_t *response_apdu,
    size_t response_length)
{
    uint8_t packet[MAX_NPDU];
    BACNET_NPDU_DATA npdu_data = { 0 };
    BACNET_ADDRESS local_address = { 0 };
    int npdu_length;
    if (!source || !service_data || !response_apdu
        || response_length == 0 || response_length > sizeof(packet) - 32u)
        return 0;
    (void)service_choice;
    datalink_get_my_address(&local_address);
    npdu_encode_npdu_data(&npdu_data, false, service_data->priority);
    npdu_length = npdu_encode_pdu(packet, source, &local_address, &npdu_data);
    if (npdu_length <= 0
        || (size_t)npdu_length + response_length > sizeof(packet))
        return 0;
    memcpy(packet + npdu_length, response_apdu, response_length);
    return datalink_send_pdu(
        source, &npdu_data, packet, (uint16_t)((size_t)npdu_length + response_length)) > 0;
}

static void handle_file_request(
    uint8_t *service_request,
    uint16_t service_length,
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data,
    avic_bacnet_file_operation_t operation,
    uint8_t service_choice)
{
    char source_ip[16];
    uint16_t source_port = 0;
    uint8_t response_apdu[MAX_NPDU];
    size_t response_length = 0;
    json_t *rpc_response = NULL;
    json_t *outcome;
    int dispatch_status;
    int encoded_length;
    if (!service_data || !source_endpoint(source, source_ip, &source_port)) {
        return;
    }
    if (!active_publisher || !service_request || service_length == 0
        || service_data->segmented_message) {
        encoded_length = abort_encode_apdu(
            response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        if (encoded_length > 0)
            (void)send_response(source, service_data, service_choice,
                response_apdu, (size_t)encoded_length);
        return;
    }
    dispatch_status = avic_bacnet_server_file_rpc_dispatch(
        active_publisher, service_data->invoke_id, source_ip, source_port,
        operation, service_request, service_length, response_apdu,
        sizeof(response_apdu), &response_length, &rpc_response);
    if (dispatch_status == 2) {
        (void)send_response(source, service_data, service_choice,
            response_apdu, response_length);
        json_decref(rpc_response);
        return;
    }
    if (dispatch_status == 0 || !json_is_object(rpc_response)) {
        encoded_length = reject_encode_apdu(
            response_apdu, service_data->invoke_id,
            REJECT_REASON_MISSING_REQUIRED_PARAMETER);
    } else {
        outcome = json_object_get(rpc_response, "outcome");
        if (json_is_string(outcome)
            && strcmp(json_string_value(outcome), "error") == 0) {
            json_t *class_value = json_object_get(rpc_response, "error_class");
            json_t *code_value = json_object_get(rpc_response, "error_code");
            if (json_is_integer(class_value) && json_is_integer(code_value)) {
                encoded_length = bacerror_encode_apdu(
                    response_apdu, service_data->invoke_id, service_choice,
                    (BACNET_ERROR_CLASS)json_integer_value(class_value),
                    (BACNET_ERROR_CODE)json_integer_value(code_value));
            } else {
                encoded_length = abort_encode_apdu(
                    response_apdu, service_data->invoke_id, ABORT_REASON_OTHER, true);
            }
        } else if (json_is_string(outcome)
            && strcmp(json_string_value(outcome), "reject") == 0) {
            json_t *reason = json_object_get(rpc_response, "reason");
            encoded_length = reject_encode_apdu(
                response_apdu, service_data->invoke_id,
                json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                        : REJECT_REASON_OTHER);
        } else {
            json_t *reason = json_object_get(rpc_response, "reason");
            encoded_length = abort_encode_apdu(
                response_apdu, service_data->invoke_id,
                json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                        : ABORT_REASON_OTHER, true);
        }
    }
    if (encoded_length > 0)
        (void)send_response(source, service_data, service_choice,
            response_apdu, (size_t)encoded_length);
    json_decref(rpc_response);
}

static void handler_atomic_read_file_rust(
    uint8_t *service_request, uint16_t service_length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    handle_file_request(service_request, service_length, source, service_data,
        AVIC_BACNET_FILE_READ, SERVICE_CONFIRMED_ATOMIC_READ_FILE);
}

static void handler_atomic_write_file_rust(
    uint8_t *service_request, uint16_t service_length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    handle_file_request(service_request, service_length, source, service_data,
        AVIC_BACNET_FILE_WRITE, SERVICE_CONFIRMED_ATOMIC_WRITE_FILE);
}

static void handler_read_range_rust(
    uint8_t *service_request,
    uint16_t service_length,
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    char source_ip[16];
    uint16_t source_port = 0;
    uint8_t response_apdu[MAX_PDU];
    size_t response_length = 0;
    json_t *rpc_response = NULL;
    json_t *outcome;
    int dispatch_status;
    int encoded_length;
    size_t max_response_length;

    if (!service_data || !source_endpoint(source, source_ip, &source_port)) return;
    max_response_length = service_data->max_resp > 0
        ? (size_t)service_data->max_resp : (size_t)MAX_APDU;
    if (max_response_length > MAX_APDU) max_response_length = MAX_APDU;
    if (!active_publisher || !service_request || service_length == 0 ||
        service_data->segmented_message) {
        encoded_length = abort_encode_apdu(
            response_apdu, service_data->invoke_id,
            ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
        if (encoded_length > 0) {
            (void)send_response(source, service_data, SERVICE_CONFIRMED_READ_RANGE,
                response_apdu, (size_t)encoded_length);
        }
        return;
    }
    dispatch_status = avic_bacnet_server_read_range_dispatch(
        active_publisher, service_data->invoke_id, source_ip, source_port,
        service_request, service_length, response_apdu, max_response_length,
        &response_length, &rpc_response);
    if (dispatch_status == 2) {
        (void)send_response(source, service_data, SERVICE_CONFIRMED_READ_RANGE,
            response_apdu, response_length);
        json_decref(rpc_response);
        return;
    }
    if (dispatch_status == 0 || !json_is_object(rpc_response)) {
        encoded_length = abort_encode_apdu(
            response_apdu, service_data->invoke_id, ABORT_REASON_OTHER, true);
    } else {
        outcome = json_object_get(rpc_response, "outcome");
        if (json_is_string(outcome) &&
            strcmp(json_string_value(outcome), "error") == 0) {
            json_t *class_value = json_object_get(rpc_response, "error_class");
            json_t *code_value = json_object_get(rpc_response, "error_code");
            if (json_is_integer(class_value) && json_is_integer(code_value)) {
                encoded_length = bacerror_encode_apdu(
                    response_apdu, service_data->invoke_id, SERVICE_CONFIRMED_READ_RANGE,
                    (BACNET_ERROR_CLASS)json_integer_value(class_value),
                    (BACNET_ERROR_CODE)json_integer_value(code_value));
            } else {
                encoded_length = abort_encode_apdu(
                    response_apdu, service_data->invoke_id, ABORT_REASON_OTHER, true);
            }
        } else if (json_is_string(outcome) &&
            strcmp(json_string_value(outcome), "reject") == 0) {
            json_t *reason = json_object_get(rpc_response, "reason");
            encoded_length = reject_encode_apdu(
                response_apdu, service_data->invoke_id,
                json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                        : REJECT_REASON_OTHER);
        } else {
            json_t *reason = json_object_get(rpc_response, "reason");
            encoded_length = abort_encode_apdu(
                response_apdu, service_data->invoke_id,
                json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                        : ABORT_REASON_OTHER, true);
        }
    }
    if (encoded_length > 0) {
        (void)send_response(source, service_data, SERVICE_CONFIRMED_READ_RANGE,
            response_apdu, (size_t)encoded_length);
    }
    json_decref(rpc_response);
}

void avic_bacnet_server_file_service_register(void)
{
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_ATOMIC_READ_FILE, handler_atomic_read_file_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_ATOMIC_WRITE_FILE, handler_atomic_write_file_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_READ_RANGE, handler_read_range_rust);
}
