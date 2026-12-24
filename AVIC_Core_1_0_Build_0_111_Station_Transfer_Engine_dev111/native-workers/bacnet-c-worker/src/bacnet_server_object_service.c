#include "bacnet_server_object_service.h"

#include <stdio.h>
#include <string.h>

#include "bacnet/abort.h"
#include "bacnet/apdu.h"
#include "bacnet/bacerror.h"
#include "bacnet/delete_object.h"
#include "bacnet/create_object.h"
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
    const BACNET_ADDRESS *source, char address[97], uint16_t *port)
{
    if (!source || !address || !port)
        return 0;
    if (source->mac_len == 6u) {
        if (snprintf(address, 97, "%u.%u.%u.%u",
                (unsigned)source->mac[0], (unsigned)source->mac[1],
                (unsigned)source->mac[2], (unsigned)source->mac[3]) <= 0)
            return 0;
        *port = (uint16_t)(((uint16_t)source->mac[4] << 8) | source->mac[5]);
        return *port != 0;
    }
    if (source->mac_len == 1u && source->mac[0] <= 127u) {
        uint16_t network = avic_bacnet_worker_active_receive_network();
        if (network == 0u || network == 0xffffu)
            return 0;
        if (snprintf(address, 97, "mstp://%u/%u",
                (unsigned)network, (unsigned)source->mac[0]) <= 0)
            return 0;
        *port = 0u; /* MS/TP peer identity has no UDP port. */
        return 1;
    }
    return 0;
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
    char source_ip[97];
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


static int append_create_initial_values(
    json_t *payload,
    const BACNET_CREATE_OBJECT_DATA *decoded)
{
    json_t *values;
    int offset = 0;
    size_t count = 0u;

    if (!payload || !decoded || decoded->application_data_len < 0
        || decoded->application_data_len > (int)sizeof(decoded->application_data))
        return 0;
    values = json_array();
    if (!values)
        return 0;

    while (offset < decoded->application_data_len) {
        BACNET_CREATE_OBJECT_PROPERTY_VALUE value = { 0 };
        int consumed;
        char encoded_hex[MAX_APDU * 2u + 1u];
        json_t *item;

        value.propertyArrayIndex = BACNET_ARRAY_ALL;
        value.priority = BACNET_NO_PRIORITY;
        consumed = create_object_decode_initial_value(
            &decoded->application_data[offset],
            (uint32_t)(decoded->application_data_len - offset), &value);
        if (consumed <= 0 || value.application_data_len < 0
            || value.application_data_len > (int)MAX_APDU
            || !value.application_data) {
            json_decref(values);
            return 0;
        }
        if (++count > 256u) {
            json_decref(values);
            return 0;
        }
        for (int i = 0; i < value.application_data_len; ++i) {
            static const char digits[] = "0123456789abcdef";
            uint8_t byte = value.application_data[i];
            encoded_hex[(size_t)i * 2u] = digits[(byte >> 4) & 0x0fu];
            encoded_hex[(size_t)i * 2u + 1u] = digits[byte & 0x0fu];
        }
        encoded_hex[(size_t)value.application_data_len * 2u] = '\0';

        item = json_object();
        if (!item
            || json_object_set_new(item, "property_id",
                json_integer((json_int_t)value.propertyIdentifier)) != 0
            || json_object_set_new(item, "array_index",
                value.propertyArrayIndex == BACNET_ARRAY_ALL
                    ? json_null()
                    : json_integer((json_int_t)value.propertyArrayIndex)) != 0
            || json_object_set_new(item, "priority",
                value.priority == BACNET_NO_PRIORITY
                    ? json_null()
                    : json_integer((json_int_t)value.priority)) != 0
            || json_object_set_new(item, "application_data_hex",
                json_string(encoded_hex)) != 0
            || json_array_append(values, item) != 0) {
            json_decref(item);
            json_decref(values);
            return 0;
        }
        json_decref(item);
        offset += consumed;
    }

    if (json_object_set(payload, "initial_values", values) != 0) {
        json_decref(values);
        return 0;
    }
    json_decref(values);
    return 1;
}

static int encode_create_object_outcome(
    uint8_t invoke_id,
    json_t *response,
    uint8_t *apdu,
    size_t capacity)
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
        json_t *created = json_object_get(response, "encoded_value");
        json_t *type = json_object_get(created, "object_type");
        json_t *instance = json_object_get(created, "instance");
        BACNET_CREATE_OBJECT_DATA ack = { 0 };
        if (!json_is_integer(type) || !json_is_integer(instance)
            || json_integer_value(type) < 0
            || json_integer_value(type) >= MAX_BACNET_OBJECT_TYPE
            || json_integer_value(instance) < 0
            || (uint64_t)json_integer_value(instance) >= BACNET_MAX_INSTANCE)
            return abort_encode_apdu(apdu, invoke_id, ABORT_REASON_OTHER, true);
        ack.object_type = (BACNET_OBJECT_TYPE)json_integer_value(type);
        ack.object_instance = (uint32_t)json_integer_value(instance);
        return create_object_ack_encode(apdu, invoke_id, &ack);
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "create_object_error") == 0) {
        json_t *error_class = json_object_get(response, "error_class");
        json_t *error_code = json_object_get(response, "error_code");
        json_t *failed_element = json_object_get(response, "first_failed_element_number");
        BACNET_CREATE_OBJECT_DATA error = { 0 };
        if (!json_is_integer(error_class) || !json_is_integer(error_code)
            || !json_is_integer(failed_element)
            || json_integer_value(error_class) < 0
            || json_integer_value(error_class) > UINT8_MAX
            || json_integer_value(error_code) < 0
            || json_integer_value(error_code) > UINT16_MAX
            || json_integer_value(failed_element) < 0
            || (uint64_t)json_integer_value(failed_element) > UINT32_MAX)
            return abort_encode_apdu(apdu, invoke_id, ABORT_REASON_OTHER, true);
        error.error_class = (BACNET_ERROR_CLASS)json_integer_value(error_class);
        error.error_code = (BACNET_ERROR_CODE)json_integer_value(error_code);
        error.first_failed_element_number =
            (BACNET_UNSIGNED_INTEGER)json_integer_value(failed_element);
        return create_object_error_ack_encode(apdu, invoke_id, &error);
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "error") == 0) {
        json_t *error_class = json_object_get(response, "error_class");
        json_t *error_code = json_object_get(response, "error_code");
        if (json_is_integer(error_class) && json_is_integer(error_code))
            return bacerror_encode_apdu(apdu, invoke_id,
                SERVICE_CONFIRMED_CREATE_OBJECT,
                (BACNET_ERROR_CLASS)json_integer_value(error_class),
                (BACNET_ERROR_CODE)json_integer_value(error_code));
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

static void handler_create_object_rust(
    uint8_t *service_request,
    uint16_t service_length,
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    char source_ip[16];
    uint16_t source_port = 0;
    BACNET_CREATE_OBJECT_DATA decoded = { 0 };
    uint8_t response_apdu[128];
    int response_length = 0;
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
    if (create_object_decode_service_request(
            service_request, service_length, &decoded) <= 0) {
        uint8_t reject_reason = REJECT_REASON_INVALID_TAG;
        if (decoded.error_code != ERROR_CODE_SUCCESS) {
            reject_reason = (uint8_t)reject_convert_error_code(decoded.error_code);
        }
        response_length = reject_encode_apdu(response_apdu, service_data->invoke_id,
            reject_reason);
        goto send;
    }

    payload = json_object();
    if (!payload
        || json_object_set_new(payload, "object_type",
            json_integer((json_int_t)decoded.object_type)) != 0
        || json_object_set_new(payload, "requested_instance",
            decoded.object_instance >= BACNET_MAX_INSTANCE
                ? json_null()
                : json_integer((json_int_t)decoded.object_instance)) != 0
        || !append_create_initial_values(payload, &decoded)) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }

    if (avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
            source_ip, source_port, "create_object", payload, &response) != 1
        || !json_is_object(response)) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    response_length = encode_create_object_outcome(
        service_data->invoke_id, response, response_apdu, sizeof(response_apdu));

send:
    if (response_length > 0)
        (void)object_send_response(source, service_data, response_apdu,
            (size_t)response_length);
    json_decref(payload);
    json_decref(response);
}

void avic_bacnet_server_object_service_register(void)
{
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_DELETE_OBJECT, handler_delete_object_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_CREATE_OBJECT, handler_create_object_rust);
}
