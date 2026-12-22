#include "bacnet_server_object_service.h"

#include <stdio.h>
#include <string.h>

#include "bacnet/abort.h"
#include "bacnet/apdu.h"
#include "bacnet/bacerror.h"
#include "bacnet/delete_object.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/npdu.h"
#include "bacnet/reject.h"
#include "bacnet/basic/service/h_apdu.h"

static avic_bacnet_telemetry_publisher *active_publisher;

void avic_bacnet_server_object_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher)
{
    active_publisher = publisher;
}

static int object_source_endpoint(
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

static int object_send_response(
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
        || apdu_length > sizeof(packet) - 32u)
        return 0;
    datalink_get_my_address(&local_address);
    npdu_encode_npdu_data(&npdu_data, false, service_data->priority);
    npdu_length = npdu_encode_pdu(packet, destination, &local_address, &npdu_data);
    if (npdu_length <= 0 || (size_t)npdu_length + apdu_length > sizeof(packet))
        return 0;
    memcpy(packet + npdu_length, apdu, apdu_length);
    return datalink_send_pdu(destination, &npdu_data, packet,
        (uint16_t)((size_t)npdu_length + apdu_length)) > 0;
}

static int encode_delete_outcome(
    uint8_t invoke_id, json_t *response, uint8_t *apdu, size_t capacity)
{
    json_t *outcome;
    if (!response || !apdu || capacity < 16u)
        return 0;
    outcome = json_object_get(response, "outcome");
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "silence") == 0)
        return 0;
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "ack") == 0) {
        apdu[0] = PDU_TYPE_SIMPLE_ACK;
        apdu[1] = invoke_id;
        apdu[2] = SERVICE_CONFIRMED_DELETE_OBJECT;
        return 3;
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "error") == 0) {
        json_t *error_class = json_object_get(response, "error_class");
        json_t *error_code = json_object_get(response, "error_code");
        if (json_is_integer(error_class) && json_is_integer(error_code)) {
            return bacerror_encode_apdu(apdu, invoke_id,
                SERVICE_CONFIRMED_DELETE_OBJECT,
                (BACNET_ERROR_CLASS)json_integer_value(error_class),
                (BACNET_ERROR_CODE)json_integer_value(error_code));
        }
        return abort_encode_apdu(apdu, invoke_id, ABORT_REASON_OTHER, true);
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "reject") == 0) {
        json_t *reason = json_object_get(response, "reason");
        return reject_encode_apdu(apdu, invoke_id,
            json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                    : REJECT_REASON_OTHER);
    }
    {
        json_t *reason = json_object_get(response, "reason");
        return abort_encode_apdu(apdu, invoke_id,
            json_is_integer(reason) ? (uint8_t)json_integer_value(reason)
                                    : ABORT_REASON_OTHER, true);
    }
}

static void handler_delete_object_rust(
    uint8_t *service_request,
    uint16_t service_length,
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    char source_ip[16];
    uint16_t source_port = 0;
    BACNET_DELETE_OBJECT_DATA decoded = { 0 };
    uint8_t response_apdu[64];
    int response_length = 0;
    json_t *object = NULL;
    json_t *payload = NULL;
    json_t *response = NULL;

    if (!service_data || !object_source_endpoint(source, source_ip, &source_port))
        return;
    if (!active_publisher || !service_request || service_length == 0) {
        response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
            REJECT_REASON_MISSING_REQUIRED_PARAMETER);
        goto send;
    }
    if (service_data->segmented_message) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_SEGMENTATION_NOT_SUPPORTED, true);
        goto send;
    }
    if (delete_object_decode_service_request(
            service_request, service_length, &decoded) <= 0) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }

    object = json_pack("{s:i,s:I}",
        "object_type", (int)decoded.object_type,
        "instance", (json_int_t)decoded.object_instance);
    payload = json_object();
    if (!object || !payload) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    if (json_object_set_new(payload, "object", object) != 0) {
        object = NULL; /* json_object_set_new consumes the value on failure too */
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    object = NULL; /* payload owns the object */

    if (avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
            source_ip, source_port, "delete_object", payload, &response) != 1
        || !json_is_object(response)) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    response_length = encode_delete_outcome(
        service_data->invoke_id, response, response_apdu, sizeof(response_apdu));

send:
    if (response_length > 0)
        (void)object_send_response(source, service_data, response_apdu,
            (size_t)response_length);
    json_decref(object);
    json_decref(payload);
    json_decref(response);
}

void avic_bacnet_server_object_service_register(void)
{
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_DELETE_OBJECT, handler_delete_object_rust);
}
