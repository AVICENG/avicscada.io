#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#include "bacnet_server_file_service.h"
#include "bacnet_server_value_codec.h"

#include <float.h>
#include <limits.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#else
#include <time.h>
#endif

#include "bacnet_server_file_rpc.h"
#include "bacnet_server_read_range.h"
#include "bacnet/basic/service/h_apdu.h"
#include "bacnet/abort.h"
#include "bacnet/bacerror.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/npdu.h"
#include "bacnet/reject.h"
#include "bacnet/wp.h"
#include "bacnet/wpm.h"
#include "bacnet/bacapp.h"
#include "bacnet/bacstr.h"

static avic_bacnet_telemetry_publisher *active_publisher;

void avic_bacnet_server_file_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher)
{
    active_publisher = publisher;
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
    char source_ip[97];
    uint16_t source_port = 0;
    uint8_t response_apdu[MAX_NPDU];
    size_t response_length = 0;
    json_t *rpc_response = NULL;
    json_t *outcome;
    int dispatch_status;
    int encoded_length;
    if (!source || !service_data || !avic_bacnet_server_peer_endpoint(source->mac, source->mac_len,
            source->net, source->adr, source->len,
            avic_bacnet_worker_active_receive_network(), source_ip, &source_port)) {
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
            && strcmp(json_string_value(outcome), "silence") == 0) {
            encoded_length = 0;
        } else if (json_is_string(outcome)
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
    char source_ip[97];
    uint16_t source_port = 0;
    uint8_t response_apdu[MAX_PDU];
    size_t response_length = 0;
    json_t *rpc_response = NULL;
    json_t *outcome;
    int dispatch_status;
    int encoded_length;
    size_t max_response_length;

    if (!source || !service_data || !avic_bacnet_server_peer_endpoint(source->mac, source->mac_len,
            source->net, source->adr, source->len,
            avic_bacnet_worker_active_receive_network(), source_ip, &source_port)) return;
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

/* ReadProperty is resolved by the Rust Station export registry.  The C
 * Worker only decodes/encodes BACnet wire values; it owns no point model. */
#include "bacnet/bacapp.h"
#include "bacnet/bacdcode.h"
#include "bacnet/bacenum.h"
#include "bacnet/rp.h"
#include "bacnet/rpm.h"
#include "bacnet/bacdcode.h"
#include "bacnet/bacstr.h"


/* Decode the concrete Rust BacnetServerServiceAck::ReadProperty envelope.
 * Keep accepting the former compact {value:{kind,value}} fixture shape while
 * validating object/property/array identity on the production envelope. */
static json_t *read_property_ack_value(
    const json_t *encoded,
    const BACNET_READ_PROPERTY_DATA *request)
{
    json_t *service_ack, *ack, *object, *object_type, *instance;
    json_t *property_id, *array_index, *value;

    if (!json_is_object((json_t *)encoded) || !request) return NULL;
    service_ack = json_object_get((json_t *)encoded, "service_ack");
    ack = json_object_get((json_t *)encoded, "value");

    if (!json_is_string(service_ack)) {
        /* Backward-compatible compact value used by older transport fixtures. */
        return json_is_object(ack) &&
            json_is_string(json_object_get(ack, "kind")) ? ack : NULL;
    }
    if (strcmp(json_string_value(service_ack), "read_property") != 0 ||
        !json_is_object(ack)) return NULL;

    object = json_object_get(ack, "object");
    object_type = json_is_object(object)
        ? json_object_get(object, "object_type") : NULL;
    instance = json_is_object(object)
        ? json_object_get(object, "instance") : NULL;
    property_id = json_object_get(ack, "property_id");
    array_index = json_object_get(ack, "array_index");
    value = json_object_get(ack, "value");

    if (!json_is_integer(object_type) ||
        json_integer_value(object_type) != (json_int_t)request->object_type ||
        !json_is_integer(instance) ||
        json_integer_value(instance) != (json_int_t)request->object_instance ||
        !json_is_integer(property_id) ||
        json_integer_value(property_id) != (json_int_t)request->object_property ||
        (request->array_index == BACNET_ARRAY_ALL
            ? !json_is_null(array_index)
            : (!json_is_integer(array_index) ||
               json_integer_value(array_index) != (json_int_t)request->array_index)) ||
        !json_is_object(value) ||
        !json_is_string(json_object_get(value, "kind"))) return NULL;
    return value;
}

static void handler_read_property_rust(
    uint8_t *service_request, uint16_t service_length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    BACNET_READ_PROPERTY_DATA request;
    char source_ip[97];
    uint16_t source_port = 0;
    json_t *object = NULL, *decoded = NULL, *response = NULL;
    json_t *outcome, *encoded, *value, *field;
    uint8_t apdu[MAX_NPDU];
    int apdu_length = 0, value_length = -1, status;
    size_t apdu_capacity;
    if (!source || !service_data || !avic_bacnet_server_peer_endpoint(source->mac, source->mac_len,
            source->net, source->adr, source->len,
            avic_bacnet_worker_active_receive_network(), source_ip, &source_port)) return;
    if (!active_publisher || !service_request || !service_length ||
        service_data->segmented_message) {
        apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
            ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
        if (apdu_length > 0) (void)send_response(source, service_data,
            SERVICE_CONFIRMED_READ_PROPERTY, apdu, (size_t)apdu_length);
        return;
    }
    memset(&request, 0, sizeof(request));
    if (rp_decode_service_request(service_request, service_length, &request) <= 0) {
        apdu_length = reject_encode_apdu(apdu, service_data->invoke_id,
            REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);
        if (apdu_length > 0) (void)send_response(source, service_data,
            SERVICE_CONFIRMED_READ_PROPERTY, apdu, (size_t)apdu_length);
        return;
    }
    object = json_pack("{s:i,s:I}", "object_type", (int)request.object_type,
        "instance", (json_int_t)request.object_instance);
    decoded = json_object();
    if (!object || !decoded ||
        json_object_set_new(decoded, "object", object) != 0 ||
        json_object_set_new(decoded, "property_id",
            json_integer((json_int_t)request.object_property)) != 0 ||
        (request.array_index != BACNET_ARRAY_ALL &&
         json_object_set_new(decoded, "array_index",
            json_integer((json_int_t)request.array_index)) != 0)) {
        json_decref(decoded);
        apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        if (apdu_length > 0) (void)send_response(source, service_data,
            SERVICE_CONFIRMED_READ_PROPERTY, apdu, (size_t)apdu_length);
        return;
    }
    status = avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
        source_ip, source_port, "read_property", decoded, &response);
    json_decref(decoded);
    if (status != 1 || !json_is_object(response)) {
        apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
    } else {
        outcome = json_object_get(response, "outcome");
        if (json_is_string(outcome) && strcmp(json_string_value(outcome), "error") == 0) {
            json_t *ec = json_object_get(response, "error_class");
            json_t *ev = json_object_get(response, "error_code");
            apdu_length = json_is_integer(ec) && json_is_integer(ev)
                ? bacerror_encode_apdu(apdu, service_data->invoke_id,
                    SERVICE_CONFIRMED_READ_PROPERTY,
                    (BACNET_ERROR_CLASS)json_integer_value(ec),
                    (BACNET_ERROR_CODE)json_integer_value(ev))
                : abort_encode_apdu(apdu, service_data->invoke_id, ABORT_REASON_OTHER, true);
        } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "reject") == 0) {
            field = json_object_get(response, "reason");
            apdu_length = reject_encode_apdu(apdu, service_data->invoke_id,
                json_is_integer(field) ? (uint8_t)json_integer_value(field) : REJECT_REASON_OTHER);
        } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "ack") == 0) {
            encoded = json_object_get(response, "encoded_value");
            value = read_property_ack_value(encoded, &request);
            apdu_length = rp_ack_encode_apdu_init(apdu, service_data->invoke_id, &request);
            if (apdu_length > 0 && (size_t)apdu_length < sizeof(apdu)) {
                request.application_data = apdu + apdu_length;
                apdu_capacity = sizeof(apdu) - (size_t)apdu_length;
                request.application_data_len = (int)apdu_capacity;
                value_length = avic_bacnet_server_encode_read_value(value,
                    request.application_data, apdu_capacity);
                if (value_length > 0) {
                    int end_length = rp_ack_encode_apdu_object_property_end(
                        request.application_data + value_length);
                    if (end_length > 0 && service_data->max_resp > 0 &&
                        (size_t)apdu_length + (size_t)value_length +
                        (size_t)end_length <= (size_t)service_data->max_resp) {
                        apdu_length += value_length + end_length;
                    } else {
                        apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
                            ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
                    }
                } else {
                    apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
                        ABORT_REASON_OTHER, true);
                }
            } else {
                apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
                    ABORT_REASON_OTHER, true);
            }
        } else {
            field = json_object_get(response, "reason");
            apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
                json_is_integer(field) ? (uint8_t)json_integer_value(field) : ABORT_REASON_OTHER, true);
        }
    }
    if (apdu_length > 0) (void)send_response(source, service_data,
        SERVICE_CONFIRMED_READ_PROPERTY, apdu, (size_t)apdu_length);
    json_decref(response);
}


/* RPM is resolved against the same Rust export registry as ReadProperty.
 * The wire worker preserves each property's independent ACK/Error result. */
static void handler_read_property_multiple_rust(
    uint8_t *service_request, uint16_t service_length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    char source_ip[97];
    uint16_t source_port = 0;
    uint16_t offset = 0;
    size_t max_response;
    json_t *decoded = NULL, *specifications = NULL, *response = NULL;
    json_t *outcome, *encoded, *ack_value, *results;
    uint8_t apdu[MAX_NPDU];
    int apdu_length = 0;
    size_t i;
    int status;

    if (!source || !service_data || !avic_bacnet_server_peer_endpoint(source->mac, source->mac_len,
            source->net, source->adr, source->len,
            avic_bacnet_worker_active_receive_network(), source_ip, &source_port))
        return;
    max_response = service_data->max_resp > 0
        ? (size_t)service_data->max_resp : (size_t)MAX_APDU;
    if (max_response > sizeof(apdu)) max_response = sizeof(apdu);

    if (!active_publisher || !service_request || service_length == 0 ||
        service_data->segmented_message) {
        apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
            service_data->segmented_message
                ? ABORT_REASON_SEGMENTATION_NOT_SUPPORTED : ABORT_REASON_OTHER,
            true);
        if (apdu_length > 0) (void)send_response(source, service_data,
            SERVICE_CONFIRMED_READ_PROP_MULTIPLE, apdu, (size_t)apdu_length);
        return;
    }

    decoded = json_object();
    specifications = json_array();
    if (!decoded || !specifications) goto rpm_internal_error;

    while (offset < service_length) {
        BACNET_RPM_DATA item = { 0 };
        json_t *object = NULL, *properties = NULL, *specification = NULL;
        size_t property_count = 0;
        int length = rpm_decode_object_id(
            service_request + offset, (unsigned)(service_length - offset), &item);
        if (length < 0) goto rpm_bad_request;
        offset = (uint16_t)(offset + length);
        object = json_pack("{s:i,s:I}", "object_type", (int)item.object_type,
            "instance", (json_int_t)item.object_instance);
        properties = json_array();
        if (!object || !properties) {
            json_decref(object); json_decref(properties);
            goto rpm_internal_error;
        }
        for (;;) {
            int property_length;
            json_t *property;
            if (rpm_decode_object_end(service_request + offset,
                    (unsigned)(service_length - offset)) > 0) {
                /* The closing tag belongs to this object's property list. */
                int end_length = rpm_decode_object_end(
                    service_request + offset, (unsigned)(service_length - offset));
                offset = (uint16_t)(offset + end_length);
                break;
            }
            property_length = rpm_decode_object_property(
                service_request + offset, (unsigned)(service_length - offset), &item);
            if (property_length < 0 || property_count >= 4096u) {
                json_decref(object); json_decref(properties);
                goto rpm_bad_request;
            }
            offset = (uint16_t)(offset + property_length);
            property = json_object();
            if (!property ||
                json_object_set_new(property, "property_id",
                    json_integer((json_int_t)item.object_property)) != 0 ||
                (item.array_index != BACNET_ARRAY_ALL &&
                 json_object_set_new(property, "array_index",
                    json_integer((json_int_t)item.array_index)) != 0) ||
                json_array_append_new(properties, property) != 0) {
                json_decref(object); json_decref(properties);
                goto rpm_internal_error;
            }
            property_count++;
        }
        if (property_count == 0 || json_array_size(specifications) >= 256u) {
            json_decref(object); json_decref(properties);
            goto rpm_bad_request;
        }
        specification = json_object();
        if (!specification ||
            json_object_set_new(specification, "object", object) != 0 ||
            json_object_set_new(specification, "properties", properties) != 0 ||
            json_array_append_new(specifications, specification) != 0)
            goto rpm_internal_error;
    }
    if (json_array_size(specifications) == 0 ||
        json_object_set_new(decoded, "specifications", specifications) != 0)
        goto rpm_internal_error;
    specifications = NULL;

    status = avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
        source_ip, source_port, "read_property_multiple", decoded, &response);
    json_decref(decoded); decoded = NULL;
    if (status != 1 || !json_is_object(response)) goto rpm_internal_error;
    outcome = json_object_get(response, "outcome");
    if (json_is_string(outcome) &&
        strcmp(json_string_value(outcome), "error") == 0) {
        json_t *ec = json_object_get(response, "error_class");
        json_t *ev = json_object_get(response, "error_code");
        apdu_length = json_is_integer(ec) && json_is_integer(ev)
            ? bacerror_encode_apdu(apdu, service_data->invoke_id,
                SERVICE_CONFIRMED_READ_PROP_MULTIPLE,
                (BACNET_ERROR_CLASS)json_integer_value(ec),
                (BACNET_ERROR_CODE)json_integer_value(ev))
            : abort_encode_apdu(apdu, service_data->invoke_id, ABORT_REASON_OTHER, true);
        goto rpm_send;
    }
    if (!json_is_string(outcome) ||
        strcmp(json_string_value(outcome), "ack") != 0) goto rpm_internal_error;

    encoded = json_object_get(response, "encoded_value");
    ack_value = encoded ? json_object_get(encoded, "value") : NULL;
    results = ack_value ? json_object_get(ack_value, "results") : NULL;
    if (!json_is_array(results) || json_array_size(results) == 0)
        goto rpm_internal_error;

    apdu_length = rpm_ack_encode_apdu_init(apdu, service_data->invoke_id);
    if (apdu_length <= 0) goto rpm_internal_error;
    {
        json_t *previous_object = NULL;
        int object_open = 0;
        for (i = 0; i < json_array_size(results); ++i) {
            json_t *result = json_array_get(results, i);
            json_t *kind = json_object_get(result, "result");
            json_t *ack = json_object_get(result, "ack");
            json_t *object = ack ? json_object_get(ack, "object")
                                 : json_object_get(result, "object");
            json_t *property_id = ack ? json_object_get(ack, "property_id")
                                      : json_object_get(result, "property_id");
            json_t *array_index = ack ? json_object_get(ack, "array_index")
                                      : json_object_get(result, "array_index");
            BACNET_RPM_DATA item = { 0 };
            uint8_t value_buffer[MAX_APDU];
            int length;
            if (!json_is_object(object) || !json_is_integer(json_object_get(object, "object_type")) ||
                !json_is_integer(json_object_get(object, "instance")) ||
                !json_is_integer(property_id) || !json_is_string(kind))
                goto rpm_internal_error;
            item.object_type = (BACNET_OBJECT_TYPE)json_integer_value(
                json_object_get(object, "object_type"));
            item.object_instance = (uint32_t)json_integer_value(
                json_object_get(object, "instance"));
            item.object_property = (BACNET_PROPERTY_ID)json_integer_value(property_id);
            item.array_index = json_is_integer(array_index)
                ? (BACNET_ARRAY_INDEX)json_integer_value(array_index) : BACNET_ARRAY_ALL;

            if (!previous_object || !json_equal(previous_object, object)) {
                if (object_open) {
                    length = rpm_ack_encode_apdu_object_end(apdu + apdu_length);
                    if (length <= 0 || (size_t)apdu_length + (size_t)length > max_response)
                        goto rpm_too_large;
                    apdu_length += length;
                }
                length = rpm_ack_encode_apdu_object_begin(apdu + apdu_length, &item);
                if (length <= 0 || (size_t)apdu_length + (size_t)length > max_response)
                    goto rpm_too_large;
                apdu_length += length;
                json_decref(previous_object);
                previous_object = json_deep_copy(object);
                if (!previous_object) goto rpm_internal_error;
                object_open = 1;
            }
            length = rpm_ack_encode_apdu_object_property(
                apdu + apdu_length, item.object_property, item.array_index);
            if (length <= 0 || (size_t)apdu_length + (size_t)length > max_response)
                goto rpm_too_large;
            apdu_length += length;

            if (strcmp(json_string_value(kind), "value") == 0) {
                json_t *value = ack ? json_object_get(ack, "value") : NULL;
                int value_length = avic_bacnet_server_encode_read_value(
                    value, value_buffer, sizeof(value_buffer));
                if (value_length <= 0) goto rpm_internal_error;
                length = rpm_ack_encode_apdu_object_property_value(
                    apdu + apdu_length, value_buffer, (unsigned)value_length);
            } else if (strcmp(json_string_value(kind), "error") == 0) {
                json_t *error = json_object_get(result, "error");
                const char *name = json_is_string(error) ? json_string_value(error) : "";
                BACNET_ERROR_CLASS error_class = ERROR_CLASS_PROPERTY;
                BACNET_ERROR_CODE error_code = ERROR_CODE_UNKNOWN_PROPERTY;
                if (strcmp(name, "unknown_object") == 0) {
                    error_class = ERROR_CLASS_OBJECT;
                    error_code = ERROR_CODE_UNKNOWN_OBJECT;
                } else if (strcmp(name, "invalid_array_index") == 0) {
                    error_code = ERROR_CODE_INVALID_ARRAY_INDEX;
                } else if (strcmp(name, "property_not_supported") == 0) {
                    /* Niagara BBacnetNiagaraHistoryDescriptor returns Error
                     * class 2 / code 27 for Enable and Log_Buffer. */
                    error_code = (BACNET_ERROR_CODE)27;
                }
                length = rpm_ack_encode_apdu_object_property_error(
                    apdu + apdu_length, error_class, error_code);
            } else {
                goto rpm_internal_error;
            }
            if (length <= 0 || (size_t)apdu_length + (size_t)length > max_response)
                goto rpm_too_large;
            apdu_length += length;
        }
        json_decref(previous_object);
        if (object_open) {
            int length = rpm_ack_encode_apdu_object_end(apdu + apdu_length);
            if (length <= 0 || (size_t)apdu_length + (size_t)length > max_response)
                goto rpm_too_large;
            apdu_length += length;
        }
    }
    goto rpm_send;

rpm_bad_request:
    apdu_length = reject_encode_apdu(apdu, service_data->invoke_id,
        REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);
    goto rpm_send;
rpm_too_large:
    apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
        ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
    goto rpm_send;
rpm_internal_error:
    apdu_length = abort_encode_apdu(apdu, service_data->invoke_id,
        ABORT_REASON_OTHER, true);
rpm_send:
    if (apdu_length > 0) (void)send_response(source, service_data,
        SERVICE_CONFIRMED_READ_PROP_MULTIPLE, apdu, (size_t)apdu_length);
    json_decref(decoded);
    json_decref(specifications);
    json_decref(response);
}


static json_t *write_value_json(const BACNET_APPLICATION_DATA_VALUE *value)
{
    if (!value) return NULL;
    switch (value->tag) {
    case BACNET_APPLICATION_TAG_NULL:
        return json_pack("{s:s}", "kind", "null");
    case BACNET_APPLICATION_TAG_BOOLEAN:
        return json_pack("{s:s,s:b}", "kind", "boolean",
            "value", value->type.Boolean);
    case BACNET_APPLICATION_TAG_UNSIGNED_INT:
        return json_pack("{s:s,s:I}", "kind", "unsigned", "value",
            (json_int_t)value->type.Unsigned_Int);
    case BACNET_APPLICATION_TAG_SIGNED_INT:
        return json_pack("{s:s,s:I}", "kind", "signed", "value",
            (json_int_t)value->type.Signed_Int);
    case BACNET_APPLICATION_TAG_REAL:
        if (!isfinite(value->type.Real)) return NULL;
        return json_pack("{s:s,s:f}", "kind", "real", "value",
            (double)value->type.Real);
    case BACNET_APPLICATION_TAG_CHARACTER_STRING: {
        const char *text = characterstring_value_const(&value->type.Character_String);
        if (!text || strlen(text) > 4096u) return NULL;
        return json_pack("{s:s,s:s}", "kind", "text", "value", text);
    }
    default:
        /* Complex/context values are never coerced into lossy scalars. */
        return NULL;
    }
}

#define WRITE_PROPERTY_CACHE_CAPACITY 128u
#define WRITE_PROPERTY_CACHE_TTL_MS 30000u
#define WRITE_PROPERTY_FINGERPRINT_MAX 8192u

/* The RPC sequence is allocated per call, so it cannot identify a BACnet
 * retransmission. Cache by peer/invoke/payload and the current Station fence. */
typedef struct {
    char source[16];
    uint16_t source_port;
    uint8_t invoke_id;
    uint64_t station_generation;
    uint64_t worker_epoch;
    char *fingerprint;
    json_t *response;
    uint64_t stored_at_ms;
} write_property_cache_entry_t;

static write_property_cache_entry_t write_property_cache[WRITE_PROPERTY_CACHE_CAPACITY];
static size_t write_property_cache_next;

static uint64_t write_property_monotonic_ms(void)
{
#ifdef _WIN32
    return (uint64_t)GetTickCount64();
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0)
        return 0u;
    return (uint64_t)now.tv_sec * 1000u + (uint64_t)now.tv_nsec / 1000000u;
#endif
}

static void write_property_cache_clear(write_property_cache_entry_t *entry)
{
    if (!entry)
        return;
    free(entry->fingerprint);
    json_decref(entry->response);
    memset(entry, 0, sizeof(*entry));
}

/* 1 = cached response, -1 = same transaction still pending, 0 = miss. */
static int write_property_cache_lookup(
    const char *source,
    uint16_t source_port,
    uint8_t invoke_id,
    uint64_t station_generation,
    uint64_t worker_epoch,
    const char *fingerprint,
    uint64_t now_ms,
    json_t **response)
{
    if (!source || !fingerprint || !response)
        return 0;
    *response = NULL;
    for (size_t i = 0; i < WRITE_PROPERTY_CACHE_CAPACITY; ++i) {
        write_property_cache_entry_t *entry = &write_property_cache[i];
        if (!entry->fingerprint)
            continue;
        if (now_ms < entry->stored_at_ms
            || now_ms - entry->stored_at_ms > WRITE_PROPERTY_CACHE_TTL_MS) {
            write_property_cache_clear(entry);
            continue;
        }
        if (entry->source_port != source_port
            || entry->invoke_id != invoke_id
            || strcmp(entry->source, source) != 0)
            continue;
        if (entry->station_generation != station_generation
            || entry->worker_epoch != worker_epoch
            || strcmp(entry->fingerprint, fingerprint) != 0) {
            write_property_cache_clear(entry);
            continue;
        }
        if (!entry->response)
            return -1;
        *response = json_incref(entry->response);
        entry->stored_at_ms = now_ms;
        return 1;
    }
    return 0;
}

static write_property_cache_entry_t *write_property_cache_reserve(
    const char *source,
    uint16_t source_port,
    uint8_t invoke_id,
    uint64_t station_generation,
    uint64_t worker_epoch,
    const char *fingerprint,
    uint64_t now_ms)
{
    size_t fingerprint_length;
    write_property_cache_entry_t *entry;
    if (!source || !fingerprint)
        return NULL;
    fingerprint_length = strlen(fingerprint);
    if (fingerprint_length == 0u
        || fingerprint_length > WRITE_PROPERTY_FINGERPRINT_MAX)
        return NULL;
    for (size_t i = 0; i < WRITE_PROPERTY_CACHE_CAPACITY; ++i) {
        write_property_cache_entry_t *candidate = &write_property_cache[i];
        if (candidate->fingerprint
            && candidate->source_port == source_port
            && candidate->invoke_id == invoke_id
            && strcmp(candidate->source, source) == 0)
            write_property_cache_clear(candidate);
    }
    entry = &write_property_cache[write_property_cache_next];
    write_property_cache_next =
        (write_property_cache_next + 1u) % WRITE_PROPERTY_CACHE_CAPACITY;
    write_property_cache_clear(entry);
    entry->fingerprint = (char *)malloc(fingerprint_length + 1u);
    if (!entry->fingerprint)
        return NULL;
    memcpy(entry->fingerprint, fingerprint, fingerprint_length + 1u);
    (void)snprintf(entry->source, sizeof(entry->source), "%s", source);
    entry->source_port = source_port;
    entry->invoke_id = invoke_id;
    entry->station_generation = station_generation;
    entry->worker_epoch = worker_epoch;
    entry->stored_at_ms = now_ms;
    return entry;
}

static void write_property_cache_complete(
    write_property_cache_entry_t *entry,
    json_t *response,
    uint64_t now_ms)
{
    if (!entry || !entry->fingerprint || !response)
        return;
    json_decref(entry->response);
    entry->response = json_incref(response);
    entry->stored_at_ms = now_ms;
}

static void handler_write_property_rust(
    uint8_t *service_request, uint16_t service_length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    char source_ip[97];
    uint16_t source_port = 0;
    BACNET_WRITE_PROPERTY_DATA request = { 0 };
    BACNET_APPLICATION_DATA_VALUE application_value = { 0 };
    json_t *decoded = NULL, *object = NULL, *value = NULL, *response = NULL;
    json_t *outcome, *error_class, *error_code;
    uint8_t response_apdu[16];
    char *fingerprint = NULL;
    uint64_t station_generation = 0, worker_epoch = 0, now_ms = 0;
    write_property_cache_entry_t *cache_entry = NULL;
    int cache_status = 0;
    int decoded_length, response_length = 0;
    if (!source || !service_data || !avic_bacnet_server_peer_endpoint(source->mac, source->mac_len,
            source->net, source->adr, source->len,
            avic_bacnet_worker_active_receive_network(), source_ip, &source_port))
        return;
    if (!active_publisher || !service_request || service_length == 0 ||
        service_data->segmented_message) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
        goto wp_send;
    }

    decoded_length = wp_decode_service_request(service_request, service_length, &request);
    if (decoded_length < 0 || decoded_length != service_length ||
        request.application_data_len <= 0 ||
        request.application_data_len > (int)sizeof(request.application_data)) {
        response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
            REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);
        goto wp_send;
    }
    decoded_length = bacapp_decode_application_data(
        request.application_data, (uint32_t)request.application_data_len,
        &application_value);
    if (decoded_length <= 0 || decoded_length != request.application_data_len) {
        response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
            REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);
        goto wp_send;
    }

    decoded = json_object();
    object = json_pack("{s:i,s:I}", "object_type", (int)request.object_type,
        "instance", (json_int_t)request.object_instance);
    value = write_value_json(&application_value);
    if (!decoded || !object || !value) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    if (json_object_set_new(decoded, "object", object) != 0) {
        object = NULL;
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    object = NULL;
    if (json_object_set_new(decoded, "property_id",
            json_integer((json_int_t)request.object_property)) != 0) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    if (request.array_index != BACNET_ARRAY_ALL &&
        json_object_set_new(decoded, "array_index",
            json_integer((json_int_t)request.array_index)) != 0) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    if (json_object_set_new(decoded, "value", value) != 0) {
        value = NULL;
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    value = NULL;
    /* Preserve omission as JSON null. Rust applies the linked ProxyExt
     * write priority for physical commands while retaining BACnet's default
     * priority-16 semantics in the Station Priority_Array. */
    if (json_object_set_new(decoded, "priority",
            request.priority == BACNET_NO_PRIORITY
                ? json_null()
                : json_integer((json_int_t)request.priority)) != 0) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    station_generation =
        avic_bacnet_telemetry_publisher_generation(active_publisher);
    worker_epoch =
        avic_bacnet_telemetry_publisher_worker_epoch(active_publisher);
    now_ms = write_property_monotonic_ms();
    fingerprint = json_dumps(decoded, JSON_COMPACT | JSON_SORT_KEYS);
    if (station_generation == 0u || worker_epoch == 0u || now_ms == 0u
        || !fingerprint || strlen(fingerprint) > WRITE_PROPERTY_FINGERPRINT_MAX) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    cache_status = write_property_cache_lookup(
        source_ip, source_port, service_data->invoke_id,
        station_generation, worker_epoch, fingerprint, now_ms, &response);
    if (cache_status == 1)
        goto wp_encode;
    if (cache_status < 0) {
        response = json_pack("{s:s,s:i}", "outcome", "abort",
            "reason", ABORT_REASON_OTHER);
        if (!response) {
            response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
                ABORT_REASON_OTHER, true);
            goto wp_cleanup;
        }
        goto wp_encode;
    }
    cache_entry = write_property_cache_reserve(
        source_ip, source_port, service_data->invoke_id,
        station_generation, worker_epoch, fingerprint, now_ms);
    if (!cache_entry) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    if (avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
            source_ip, source_port, "write_property", decoded, &response) != 1 ||
        !json_is_object(response)) {
        json_decref(response);
        response = json_pack("{s:s,s:i}", "outcome", "abort",
            "reason", ABORT_REASON_OTHER);
    }
    if (!json_is_object(response)) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    {
        uint64_t completed_ms = write_property_monotonic_ms();
        write_property_cache_complete(
            cache_entry, response, completed_ms == 0u ? now_ms : completed_ms);
    }

wp_encode:
    if (!json_is_object(response)) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto wp_cleanup;
    }
    outcome = json_object_get(response, "outcome");
    if (json_is_string(outcome) && strcmp(json_string_value(outcome), "silence") == 0) {
        response_length = 0;
    } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "ack") == 0) {
        /* Confirmed WriteProperty returns a SimpleACK only after Rust has
         * authorized, durably audited, and swapped the Station model. */
        response_apdu[0] = PDU_TYPE_SIMPLE_ACK;
        response_apdu[1] = service_data->invoke_id;
        response_apdu[2] = SERVICE_CONFIRMED_WRITE_PROPERTY;
        response_length = 3;
    } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "error") == 0) {
        error_class = json_object_get(response, "error_class");
        error_code = json_object_get(response, "error_code");
        response_length = json_is_integer(error_class) && json_is_integer(error_code)
            ? bacerror_encode_apdu(response_apdu, service_data->invoke_id,
                SERVICE_CONFIRMED_WRITE_PROPERTY,
                (BACNET_ERROR_CLASS)json_integer_value(error_class),
                (BACNET_ERROR_CODE)json_integer_value(error_code))
            : abort_encode_apdu(response_apdu, service_data->invoke_id,
                ABORT_REASON_OTHER, true);
    } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "reject") == 0) {
        json_t *reason = json_object_get(response, "reason");
        response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
            json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                    : REJECT_REASON_OTHER);
    } else {
        json_t *reason = json_object_get(response, "reason");
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                    : ABORT_REASON_OTHER, true);
    }

wp_cleanup:
    free(fingerprint);
    json_decref(decoded);
    json_decref(response);
wp_send:
    if (response_length > 0)
        (void)send_response(source, service_data, SERVICE_CONFIRMED_WRITE_PROPERTY,
            response_apdu, (size_t)response_length);
}


static int append_wpm_write(json_t *writes, const BACNET_WRITE_PROPERTY_DATA *request)
{
    BACNET_APPLICATION_DATA_VALUE application_value = { 0 };
    json_t *write = NULL, *object = NULL, *value = NULL;
    int decoded_length;
    int status = 0;
    if (!writes || !request || request->application_data_len <= 0 ||
        request->application_data_len > (int)sizeof(request->application_data))
        return 0;
    decoded_length = bacapp_decode_application_data(
        request->application_data, (uint32_t)request->application_data_len,
        &application_value);
    if (decoded_length <= 0 || decoded_length != request->application_data_len)
        return 0;
    object = json_pack("{s:i,s:I}", "object_type", (int)request->object_type,
        "instance", (json_int_t)request->object_instance);
    value = write_value_json(&application_value);
    write = json_object();
    if (!object || !value || !write) goto done;
    if (json_object_set_new(write, "object", object) != 0) {
        object = NULL;
        goto done;
    }
    object = NULL;
    if (json_object_set_new(write, "property_id",
            json_integer((json_int_t)request->object_property)) != 0)
        goto done;
    if (request->array_index != BACNET_ARRAY_ALL &&
        json_object_set_new(write, "array_index",
            json_integer((json_int_t)request->array_index)) != 0)
        goto done;
    if (json_object_set_new(write, "value", value) != 0) {
        value = NULL;
        goto done;
    }
    value = NULL;
    /* WPM priority is optional just like WriteProperty. Do not turn
     * BACNET_NO_PRIORITY (zero) into an invalid explicit priority. */
    if (json_object_set_new(write, "priority",
            request->priority == BACNET_NO_PRIORITY
                ? json_null()
                : json_integer((json_int_t)request->priority)) != 0)
        goto done;
    status = json_array_append_new(writes, write) == 0;
    write = NULL;
done:
    json_decref(object);
    json_decref(value);
    json_decref(write);
    return status;
}

static void handler_write_property_multiple_rust(
    uint8_t *service_request, uint16_t service_length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    char source_ip[97];
    uint16_t source_port = 0;
    uint16_t offset = 0;
    size_t write_count = 0;
    json_t *decoded = NULL, *writes = NULL, *response = NULL;
    json_t *outcome, *error_class, *error_code;
    uint8_t response_apdu[32];
    int response_length = 0;
    if (!source || !service_data || !avic_bacnet_server_peer_endpoint(source->mac, source->mac_len,
            source->net, source->adr, source->len,
            avic_bacnet_worker_active_receive_network(), source_ip, &source_port))
        return;
    if (!active_publisher || !service_request || service_length == 0 ||
        service_data->segmented_message) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
        goto wpm_send;
    }
    decoded = json_object();
    writes = json_array();
    if (!decoded || !writes) goto wpm_internal_error;

    while (offset < service_length) {
        BACNET_WRITE_PROPERTY_DATA item = { 0 };
        int length = wpm_decode_object_id(
            service_request + offset, (uint16_t)(service_length - offset), &item);
        size_t object_write_count = 0;
        if (length <= 0) goto wpm_bad_request;
        offset = (uint16_t)(offset + length);
        for (;;) {
            int closing_length = 0;
            if (bacnet_is_closing_tag_number(service_request + offset,
                    (unsigned)(service_length - offset), 1, &closing_length)) {
                offset = (uint16_t)(offset + closing_length);
                break;
            }
            length = wpm_decode_object_property(
                service_request + offset, (uint16_t)(service_length - offset), &item);
            if (length <= 0 || write_count >= 1024u)
                goto wpm_bad_request;
            offset = (uint16_t)(offset + length);
            if (!append_wpm_write(writes, &item))
                goto wpm_bad_request;
            ++write_count;
            ++object_write_count;
        }
        if (object_write_count == 0)
            goto wpm_bad_request;
    }
    if (write_count == 0)
        goto wpm_internal_error;
    {
        int set_status = json_object_set_new(decoded, "writes", writes);
        writes = NULL; /* json_object_set_new steals the reference on all paths */
        if (set_status != 0)
            goto wpm_internal_error;
    }

    if (avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
            source_ip, source_port, "write_property_multiple", decoded, &response) != 1 ||
        !json_is_object(response))
        goto wpm_internal_error;

    outcome = json_object_get(response, "outcome");
    if (json_is_string(outcome) && strcmp(json_string_value(outcome), "ack") == 0) {
        /* The Rust station dispatcher commits the complete WPM candidate and
         * durable audit batch before this SimpleACK is emitted. */
        response_apdu[0] = PDU_TYPE_SIMPLE_ACK;
        response_apdu[1] = service_data->invoke_id;
        response_apdu[2] = SERVICE_CONFIRMED_WRITE_PROP_MULTIPLE;
        response_length = 3;
    } else if (json_is_string(outcome) &&
        strcmp(json_string_value(outcome), "write_property_multiple_error") == 0) {
        BACNET_WRITE_PROPERTY_DATA failed = { 0 };
        json_t *object_type = json_object_get(response, "object_type");
        json_t *object_instance = json_object_get(response, "object_instance");
        json_t *property_id = json_object_get(response, "property_id");
        json_t *array_index = json_object_get(response, "array_index");
        error_class = json_object_get(response, "error_class");
        error_code = json_object_get(response, "error_code");
        if (json_is_integer(object_type) && json_is_integer(object_instance) &&
            json_is_integer(property_id) && json_is_integer(error_class) &&
            json_is_integer(error_code)) {
            failed.object_type = (BACNET_OBJECT_TYPE)json_integer_value(object_type);
            failed.object_instance = (uint32_t)json_integer_value(object_instance);
            failed.object_property = (uint32_t)json_integer_value(property_id);
            failed.array_index = json_is_integer(array_index)
                ? (uint32_t)json_integer_value(array_index) : BACNET_ARRAY_ALL;
            failed.error_class = (BACNET_ERROR_CLASS)json_integer_value(error_class);
            failed.error_code = (BACNET_ERROR_CODE)json_integer_value(error_code);
            response_length = wpm_error_ack_encode_apdu(
                response_apdu, service_data->invoke_id, &failed);
        } else {
            response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
                ABORT_REASON_OTHER, true);
        }
    } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "error") == 0) {
        error_class = json_object_get(response, "error_class");
        error_code = json_object_get(response, "error_code");
        response_length = json_is_integer(error_class) && json_is_integer(error_code)
            ? bacerror_encode_apdu(response_apdu, service_data->invoke_id,
                SERVICE_CONFIRMED_WRITE_PROP_MULTIPLE,
                (BACNET_ERROR_CLASS)json_integer_value(error_class),
                (BACNET_ERROR_CODE)json_integer_value(error_code))
            : abort_encode_apdu(response_apdu, service_data->invoke_id,
                ABORT_REASON_OTHER, true);
    } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "reject") == 0) {
        json_t *reason = json_object_get(response, "reason");
        response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
            json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                    : REJECT_REASON_OTHER);
    } else {
        json_t *reason = json_object_get(response, "reason");
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                    : ABORT_REASON_OTHER, true);
    }
    goto wpm_cleanup;

wpm_bad_request:
    response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
        REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);
    goto wpm_cleanup;
wpm_internal_error:
    response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
        ABORT_REASON_OTHER, true);
wpm_cleanup:
    json_decref(decoded);
    json_decref(writes);
    json_decref(response);
wpm_send:
    if (response_length > 0)
        (void)send_response(source, service_data,
            SERVICE_CONFIRMED_WRITE_PROP_MULTIPLE,
            response_apdu, (size_t)response_length);
}

void avic_bacnet_server_file_service_register(void)
{
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_READ_PROPERTY, handler_read_property_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_WRITE_PROPERTY, handler_write_property_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_WRITE_PROP_MULTIPLE, handler_write_property_multiple_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_READ_PROP_MULTIPLE, handler_read_property_multiple_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_ATOMIC_READ_FILE, handler_atomic_read_file_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_ATOMIC_WRITE_FILE, handler_atomic_write_file_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_READ_RANGE, handler_read_range_rust);
}
