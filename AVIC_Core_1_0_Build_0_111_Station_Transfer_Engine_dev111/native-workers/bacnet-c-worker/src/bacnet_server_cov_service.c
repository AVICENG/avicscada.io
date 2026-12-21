#include "bacnet_server_cov_service.h"

#include <stdio.h>
#include <string.h>

#include "bacnet_server_cov_apdu.h"
#include "bacnet/abort.h"
#include "bacnet/bacerror.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/npdu.h"
#include "bacnet/reject.h"
#include "bacnet/basic/service/h_apdu.h"

static avic_bacnet_telemetry_publisher *active_publisher;

void avic_bacnet_server_cov_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher)
{
    active_publisher = publisher;
}

static int cov_source_endpoint(
    const BACNET_ADDRESS *source, char address[16], uint16_t *port)
{
    if (!source || !address || !port || source->mac_len != 6u) return 0;
    if (snprintf(address, 16, "%u.%u.%u.%u",
            (unsigned)source->mac[0], (unsigned)source->mac[1],
            (unsigned)source->mac[2], (unsigned)source->mac[3]) <= 0)
        return 0;
    *port = (uint16_t)(((uint16_t)source->mac[4] << 8) | source->mac[5]);
    return *port != 0;
}

static int cov_send_response(
    BACNET_ADDRESS *destination,
    BACNET_CONFIRMED_SERVICE_DATA *service_data,
    const uint8_t *apdu,
    size_t apdu_length)
{
    uint8_t packet[MAX_NPDU];
    BACNET_NPDU_DATA npdu_data = { 0 };
    BACNET_ADDRESS local_address = { 0 };
    int npdu_length;
    if (!destination || !service_data || !apdu || apdu_length == 0
        || apdu_length > sizeof(packet) - 32u) return 0;
    datalink_get_my_address(&local_address);
    npdu_encode_npdu_data(&npdu_data, false, service_data->priority);
    npdu_length = npdu_encode_pdu(packet, destination, &local_address, &npdu_data);
    if (npdu_length <= 0 || (size_t)npdu_length + apdu_length > sizeof(packet))
        return 0;
    memcpy(packet + npdu_length, apdu, apdu_length);
    return datalink_send_pdu(destination, &npdu_data, packet,
        (uint16_t)((size_t)npdu_length + apdu_length)) > 0;
}

static void handle_cov_subscribe(
    uint8_t *service_request,
    uint16_t service_length,
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data,
    avic_bacnet_cov_subscribe_kind_t kind,
    const char *service_name,
    uint8_t service_choice)
{
    char source_ip[16];
    uint16_t source_port = 0;
    avic_bacnet_cov_subscribe_request_t decoded;
    avic_bacnet_cov_apdu_status_t decode_status;
    json_t *payload = NULL;
    json_t *object = NULL;
    json_t *response = NULL;
    json_t *outcome;
    uint8_t response_apdu[16];
    int response_length = 0;
    int rpc_status;

    if (!service_data || !cov_source_endpoint(source, source_ip, &source_port))
        return;
    if (!active_publisher || !service_request || service_length == 0
        || service_data->segmented_message) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
        goto send;
    }

    decode_status = avic_bacnet_cov_decode_subscribe(
        kind, service_request, service_length, &decoded);
    if (decode_status != AVIC_BACNET_COV_APDU_OK) {
        response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
            REJECT_REASON_INVALID_PARAMETER_DATA_TYPE);
        goto send;
    }

    payload = json_object();
    object = json_pack("{s:i,s:I}", "object_type", (int)decoded.object_type,
        "instance", (json_int_t)decoded.object_instance);
    if (!payload || !object
        || json_object_set_new(payload, "subscriber_process_id",
            json_integer((json_int_t)decoded.subscriber_process_id)) != 0
        || json_object_set_new(payload, "monitored_object", object) != 0) {
        object = NULL;
        goto internal_error;
    }
    object = NULL; /* json_object_set_new transfers ownership */
    if (json_object_set_new(payload, "confirmed_notifications",
            json_boolean(decoded.confirmed_notifications != 0)) != 0
        || json_object_set_new(payload, "lifetime_seconds",
            json_integer((json_int_t)decoded.lifetime_seconds)) != 0
        || json_object_set_new(payload, "cancellation",
            json_boolean(decoded.cancellation != 0)) != 0)
        goto internal_error;

    if (kind == AVIC_BACNET_COV_SUBSCRIBE_PROPERTY) {
        if (json_object_set_new(payload, "property_id",
                json_integer((json_int_t)decoded.property_id)) != 0)
            goto internal_error;
        if (decoded.has_array_index
            && json_object_set_new(payload, "array_index",
                json_integer((json_int_t)decoded.array_index)) != 0)
            goto internal_error;
        if (decoded.has_cov_increment
            && json_object_set_new(payload, "cov_increment",
                json_real((double)decoded.cov_increment)) != 0)
            goto internal_error;
    }

    rpc_status = avic_bacnet_server_rpc_call(active_publisher,
        service_data->invoke_id, source_ip, source_port, service_name,
        payload, &response);
    if (rpc_status != 1 || !json_is_object(response))
        goto internal_error;

    outcome = json_object_get(response, "outcome");
    if (json_is_string(outcome) && strcmp(json_string_value(outcome), "silence") == 0) {
        response_length = 0;
    } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "ack") == 0) {
        response_apdu[0] = PDU_TYPE_SIMPLE_ACK;
        response_apdu[1] = service_data->invoke_id;
        response_apdu[2] = service_choice;
        response_length = 3;
    } else if (json_is_string(outcome) && strcmp(json_string_value(outcome), "error") == 0) {
        json_t *error_class = json_object_get(response, "error_class");
        json_t *error_code = json_object_get(response, "error_code");
        response_length = json_is_integer(error_class) && json_is_integer(error_code)
            ? bacerror_encode_apdu(response_apdu, service_data->invoke_id,
                service_choice,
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
    goto send;

internal_error:
    response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
        ABORT_REASON_OTHER, true);
send:
    if (response_length > 0)
        (void)cov_send_response(source, service_data, response_apdu,
            (size_t)response_length);
    json_decref(payload);
    json_decref(object);
    json_decref(response);
}

static void handler_subscribe_cov(
    uint8_t *request, uint16_t length, BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *data)
{
    handle_cov_subscribe(request, length, source, data,
        AVIC_BACNET_COV_SUBSCRIBE_OBJECT, "subscribe_cov",
        SERVICE_CONFIRMED_SUBSCRIBE_COV);
}

static void handler_subscribe_cov_property(
    uint8_t *request, uint16_t length, BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *data)
{
    handle_cov_subscribe(request, length, source, data,
        AVIC_BACNET_COV_SUBSCRIBE_PROPERTY, "subscribe_cov_property",
        SERVICE_CONFIRMED_SUBSCRIBE_COV_PROPERTY);
}

void avic_bacnet_server_cov_service_register(void)
{
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_SUBSCRIBE_COV, handler_subscribe_cov);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_SUBSCRIBE_COV_PROPERTY, handler_subscribe_cov_property);
}
