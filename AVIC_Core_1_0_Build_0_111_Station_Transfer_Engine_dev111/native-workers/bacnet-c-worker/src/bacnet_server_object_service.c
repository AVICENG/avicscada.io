#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#include "bacnet_server_object_service.h"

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

#include "bacnet/abort.h"
#include "bacnet/apdu.h"
#include "bacnet/bacerror.h"
#include "bacnet/delete_object.h"
#include "bacnet/create_object.h"
#include "bacnet/wp.h"
#include "value_codec.h"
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

#define WRITE_PROPERTY_CACHE_CAPACITY 128u
#define WRITE_PROPERTY_CACHE_TTL_MS 10000u
#define WRITE_PROPERTY_FINGERPRINT_MAX 8192u

/* The RPC sequence is allocated per call, so it cannot identify a BACnet
 * retransmission. Key the bounded replay cache by APDU peer/invoke/payload
 * and the authenticated Station generation/Worker epoch. */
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

static int encode_write_property_outcome(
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
        apdu[2] = SERVICE_CONFIRMED_WRITE_PROPERTY;
        return 3;
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "error") == 0) {
        json_t *error_class = json_object_get(response, "error_class");
        json_t *error_code = json_object_get(response, "error_code");
        if (json_is_integer(error_class) && json_is_integer(error_code)
            && json_integer_value(error_class) >= 0
            && json_integer_value(error_class) <= (json_int_t)UINT8_MAX
            && json_integer_value(error_code) >= 0
            && json_integer_value(error_code) <= (json_int_t)UINT16_MAX) {
            return bacerror_encode_apdu(apdu, invoke_id,
                SERVICE_CONFIRMED_WRITE_PROPERTY,
                (BACNET_ERROR_CLASS)json_integer_value(error_class),
                (BACNET_ERROR_CODE)json_integer_value(error_code));
        }
        return abort_encode_apdu(apdu, invoke_id, ABORT_REASON_OTHER, true);
    }
    if (json_is_string(outcome)
        && strcmp(json_string_value(outcome), "reject") == 0) {
        json_t *reason = json_object_get(response, "reason");
        return reject_encode_apdu(apdu, invoke_id,
            json_is_integer(reason) && json_integer_value(reason) >= 0
                && json_integer_value(reason) <= (json_int_t)UINT8_MAX
                ? (uint8_t)json_integer_value(reason)
                : REJECT_REASON_OTHER);
    }
    {
        json_t *reason = json_object_get(response, "reason");
        return abort_encode_apdu(apdu, invoke_id,
            json_is_integer(reason) && json_integer_value(reason) >= 0
                && json_integer_value(reason) <= UINT8_MAX
                ? (uint8_t)json_integer_value(reason)
                : ABORT_REASON_OTHER, true);
    }
}

static void handler_write_property_rust(
    uint8_t *service_request,
    uint16_t service_length,
    BACNET_ADDRESS *source,
    BACNET_CONFIRMED_SERVICE_DATA *service_data)
{
    char source_ip[16];
    uint16_t source_port = 0;
    BACNET_WRITE_PROPERTY_DATA decoded = { 0 };
    uint8_t response_apdu[128];
    int response_length = 0;
    int decoded_length = 0;
    json_t *object = NULL;
    json_t *decoded_value = NULL;
    json_t *value = NULL;
    json_t *payload = NULL;
    json_t *response = NULL;
    char *fingerprint = NULL;
    uint64_t now_ms = 0;
    uint64_t station_generation = 0;
    uint64_t worker_epoch = 0;
    write_property_cache_entry_t *cache_entry = NULL;
    int cache_status;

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
    station_generation =
        avic_bacnet_telemetry_publisher_generation(active_publisher);
    worker_epoch =
        avic_bacnet_telemetry_publisher_worker_epoch(active_publisher);
    if (station_generation == 0u || worker_epoch == 0u) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    decoded.array_index = BACNET_ARRAY_ALL;
    decoded.priority = BACNET_NO_PRIORITY;
    decoded_length = wp_decode_service_request(service_request, service_length, &decoded);
    if (decoded_length <= 0) {
        if (decoded.error_code != ERROR_CODE_SUCCESS) {
            response_length = bacerror_encode_apdu(response_apdu,
                service_data->invoke_id, SERVICE_CONFIRMED_WRITE_PROPERTY,
                decoded.error_class, decoded.error_code);
        } else {
            response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
                ABORT_REASON_OTHER, true);
        }
        goto send;
    }
    if ((unsigned)decoded_length != (unsigned)service_length
        || decoded.application_data_len <= 0
        || (unsigned)decoded.application_data_len > MAX_APDU) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }

    decoded_value = avic_bacnet_decode_application_value_or_sequence(
        decoded.application_data, (size_t)decoded.application_data_len);
    value = avic_bacnet_value_codec_to_station_rpc(decoded_value);
    object = json_pack("{s:i,s:I}",
        "object_type", (int)decoded.object_type,
        "instance", (json_int_t)decoded.object_instance);
    payload = json_object();
    if (!value || !object || !payload) {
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
    object = NULL;
    if (json_object_set_new(payload, "property_id",
            json_integer((json_int_t)decoded.object_property)) != 0
        || json_object_set_new(payload, "array_index",
            decoded.array_index == BACNET_ARRAY_ALL
                ? json_null()
                : json_integer((json_int_t)decoded.array_index)) != 0
        || json_object_set_new(payload, "priority",
            json_integer(decoded.priority == BACNET_NO_PRIORITY
                ? 16 : (json_int_t)decoded.priority)) != 0) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    if (json_object_set_new(payload, "value", value) != 0) {
        value = NULL;
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    value = NULL;

    fingerprint = json_dumps(payload, JSON_COMPACT | JSON_SORT_KEYS);
    now_ms = write_property_monotonic_ms();
    if (!fingerprint || strlen(fingerprint) > WRITE_PROPERTY_FINGERPRINT_MAX
        || now_ms == 0u) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }
    cache_status = write_property_cache_lookup(
        source_ip, source_port, service_data->invoke_id,
        station_generation, worker_epoch, fingerprint, now_ms, &response);
    if (cache_status == 1) {
        response_length = encode_write_property_outcome(
            service_data->invoke_id, response, response_apdu, sizeof(response_apdu));
        goto send;
    }
    if (cache_status < 0) {
        response = json_pack("{s:s,s:i}", "outcome", "abort",
            "reason", ABORT_REASON_OTHER);
        response_length = encode_write_property_outcome(
            service_data->invoke_id, response, response_apdu, sizeof(response_apdu));
        goto send;
    }
    cache_entry = write_property_cache_reserve(
        source_ip, source_port, service_data->invoke_id,
        station_generation, worker_epoch, fingerprint, now_ms);
    if (!cache_entry) {
        response_length = abort_encode_apdu(response_apdu, service_data->invoke_id,
            ABORT_REASON_OTHER, true);
        goto send;
    }

    if (avic_bacnet_server_rpc_call(active_publisher, service_data->invoke_id,
            source_ip, source_port, "write_property", payload, &response) != 1
        || !json_is_object(response)) {
        json_decref(response);
        response = json_pack("{s:s,s:i}", "outcome", "abort",
            "reason", ABORT_REASON_OTHER);
    }
    {
        uint64_t completed_ms = write_property_monotonic_ms();
        write_property_cache_complete(
            cache_entry, response, completed_ms == 0u ? now_ms : completed_ms);
    }
    response_length = encode_write_property_outcome(
        service_data->invoke_id, response, response_apdu, sizeof(response_apdu));

send:
    if (response_length > 0)
        (void)object_send_response(source, service_data, response_apdu,
            (size_t)response_length);
    free(fingerprint);
    json_decref(object);
    json_decref(decoded_value);
    json_decref(value);
    json_decref(payload);
    json_decref(response);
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
        SERVICE_CONFIRMED_WRITE_PROPERTY, handler_write_property_rust);
    /* Keep WritePropertyMultiple unregistered until Station exposes an
     * atomic multi-point command and durable all-or-nothing audit commit. */
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_DELETE_OBJECT, handler_delete_object_rust);
    apdu_set_confirmed_handler(
        SERVICE_CONFIRMED_CREATE_OBJECT, handler_create_object_rust);
}
