#include "bacnet_server_device_service.h"

#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "bacnet/abort.h"
#include "bacnet/apdu.h"
#include "bacnet/bacerror.h"
#include "bacnet/bacstr.h"
#include "bacnet/dcc.h"
#include "bacnet/datalink/datalink.h"
#include "bacnet/npdu.h"
#include "bacnet/rd.h"
#include "bacnet/reject.h"
#include "bacnet/basic/service/h_apdu.h"

static avic_bacnet_telemetry_publisher *active_publisher;

void avic_bacnet_server_device_service_set_publisher(
    avic_bacnet_telemetry_publisher *publisher)
{
    active_publisher = publisher;
}

static int device_source_endpoint(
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

static int device_send_response(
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

static int set_password(json_t *payload, BACNET_CHARACTER_STRING *password)
{
    size_t length;
    const char *value;
    json_t *encoded;
    if (!payload || !password)
        return 0;
    length = characterstring_length(password);
    if (length == 0)
        return 1;
    value = characterstring_value(password);
    if (!value)
        return 0;
    encoded = json_stringn(value, length);
    if (!encoded)
        return 0;
    if (json_object_set_new(payload, "password", encoded) != 0)
        return 0;
    return 1;
}


static void clear_payload_password(json_t *payload)
{
    json_t *value = payload ? json_object_get(payload, "password") : NULL;
    if (json_is_string(value)) {
        const char *secret = json_string_value(value);
        size_t length = json_string_length(value);
        volatile char *cursor = (volatile char *)(uintptr_t)secret;
        while (secret && length-- > 0)
            *cursor++ = 0;
    }
}

static int encode_rpc_outcome(
    uint8_t invoke_id,
    uint8_t service_choice,
    json_t *response,
    uint8_t *apdu,
    size_t capacity)
{
    json_t *outcome;
    if (!response || !apdu || capacity < 16u)
        return 0;
    outcome = json_object_get(response, "outcome");
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "silence") == 0) {
        return 0;
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "ack") == 0) {
        apdu[0] = PDU_TYPE_SIMPLE_ACK;
        apdu[1] = invoke_id;
        apdu[2] = service_choice;
        return 3;
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "error") == 0) {
        json_t *error_class = json_object_get(response, "error_class");
        json_t *error_code = json_object_get(response, "error_code");
        if (json_is_integer(error_class) && json_is_integer(error_code)) {
            return bacerror_encode_apdu(apdu, invoke_id, service_choice,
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

static void handle_device_request(
    uint8_t *service_request,
    uint16_t service_length,
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data,
    uint8_t service_choice,
    int reinitialize)
{
    char source_ip[16];
    uint16_t source_port = 0;
    BACNET_CHARACTER_STRING password;
    BACNET_COMMUNICATION_ENABLE_DISABLE dcc_mode = COMMUNICATION_ENABLE;
    uint16_t dcc_duration_minutes = 0;
    uint8_t response_apdu[32];
    int response_length = 0;
    int decode_status;
    json_t *payload = NULL;
    json_t *response = NULL;
    if (!service_data || !device_source_endpoint(source, source_ip, &source_port))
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
    memset(&password, 0, sizeof(password));
    payload = json_object();
    if (!payload)
        goto internal_error;

    if (!reinitialize) {
        const char *mode_name;
        decode_status = dcc_decode_service_request(
            service_request, service_length, &dcc_duration_minutes, &dcc_mode, &password);
        if (decode_status == BACNET_STATUS_REJECT) {
            response_length = reject_encode_apdu(response_apdu,
                service_data->invoke_id, REJECT_REASON_PARAMETER_OUT_OF_RANGE);
            goto send;
        }
        if (decode_status < 0)
            goto malformed;
        switch (dcc_mode) {
            case COMMUNICATION_ENABLE:
                mode_name = "enable";
                break;
            case COMMUNICATION_DISABLE:
                mode_name = "disable";
                break;
            case COMMUNICATION_DISABLE_INITIATION:
                mode_name = "disable_initiation";
                break;
            default:
                response_length = reject_encode_apdu(response_apdu,
                    service_data->invoke_id, REJECT_REASON_UNDEFINED_ENUMERATION);
                goto send;
        }
        if (json_object_set_new(payload, "mode", json_string(mode_name)) != 0
            || json_object_set_new(payload, "duration_minutes",
                json_integer((json_int_t)dcc_duration_minutes)) != 0
            || !set_password(payload, &password))
            goto internal_error;
    } else {
        BACNET_REINITIALIZED_STATE operation = BACNET_REINIT_IDLE;
        const char *operation_name;
        decode_status = rd_decode_service_request(
            service_request, service_length, &operation, &password);
        if (decode_status < 0)
            goto malformed;
        switch (operation) {
            case BACNET_REINIT_COLDSTART: operation_name = "cold_start"; break;
            case BACNET_REINIT_WARMSTART: operation_name = "warm_start"; break;
            case BACNET_REINIT_STARTBACKUP: operation_name = "start_backup"; break;
            case BACNET_REINIT_ENDBACKUP: operation_name = "end_backup"; break;
            case BACNET_REINIT_STARTRESTORE: operation_name = "start_restore"; break;
            case BACNET_REINIT_ENDRESTORE: operation_name = "end_restore"; break;
            case BACNET_REINIT_ABORTRESTORE: operation_name = "abort_restore"; break;
            /* Niagara 4.7 DeviceHandler accepts ReinitializeDevice states 0..6.
             * The newer stack's Activate_Changes extension is not part of this
             * Niagara-compatible service contract. */
            case BACNET_REINIT_ACTIVATE_CHANGES:
            default:
                response_length = reject_encode_apdu(response_apdu,
                    service_data->invoke_id, REJECT_REASON_UNDEFINED_ENUMERATION);
                goto send;
        }
        if (json_object_set_new(payload, "operation",
                json_string(operation_name)) != 0
            || !set_password(payload, &password))
            goto internal_error;
    }

    if (avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
            source_ip, source_port,
            reinitialize ? "reinitialize_device" : "device_communication_control",
            payload, &response) != 1 || !json_is_object(response))
        goto internal_error;
    response_length = encode_rpc_outcome(service_data->invoke_id,
        service_choice, response, response_apdu, sizeof(response_apdu));
    if (!reinitialize) {
        json_t *outcome = json_object_get(response, "outcome");
        if (json_is_string(outcome)
            && strcmp(json_string_value(outcome), "ack") == 0) {
            /* Protocol-stack mirror only. Rust Station remains authoritative. */
            (void)dcc_set_status_duration(dcc_mode, dcc_duration_minutes);
        }
    }
    goto send;

malformed:
    response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
        ABORT_REASON_OTHER, true);
    goto send;
internal_error:
    response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
        ABORT_REASON_OTHER, true);
send:
    if (response_length > 0)
        (void)device_send_response(source, service_data, response_apdu,
            (size_t)response_length);
    clear_payload_password(payload);
    json_decref(payload);
    json_decref(response);
    memset(&password, 0, sizeof(password));
}

static void handler_device_communication_control(
    uint8_t *request, uint16_t length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *data)
{
    handle_device_request(request, length, source, data,
        SERVICE_CONFIRMED_DEVICE_COMMUNICATION_CONTROL, 0);
}

static void handler_reinitialize_device(
    uint8_t *request, uint16_t length,
    BACNET_ADDRESS *source, BACNET_CONFIRMED_SERVICE_DATA *data)
{
    handle_device_request(request, length, source, data,
        SERVICE_CONFIRMED_REINITIALIZE_DEVICE, 1);
}

void avic_bacnet_server_device_service_register(void)
{
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_DEVICE_COMMUNICATION_CONTROL,
        handler_device_communication_control);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_REINITIALIZE_DEVICE,
        handler_reinitialize_device);
}
