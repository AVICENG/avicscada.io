#include "bacnet_server_cov_worker.h"

#include <float.h>
#include <limits.h>
#include <math.h>
#include <string.h>

#include <jansson.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#else
#include <arpa/inet.h>
#endif

#include "bacnet/bacdef.h"
#include "bacnet/bacstr.h"
#include "bacnet/cov.h"
#include "bacnet_server_cov_transport.h"

#define COV_WORKER_LEASE_MS 15000u
#define COV_WORKER_POLL_INTERVAL_MS 50u

static uint64_t last_claim_ms;
static int claim_clock_started;

static int json_u32(json_t *object, const char *key, uint32_t *out)
{
    json_t *value = json_object_get(object, key);
    if (!json_is_integer(value)) return 0;
    json_int_t number = json_integer_value(value);
    if (number < 0 || (uint64_t)number > UINT32_MAX) return 0;
    *out = (uint32_t)number;
    return 1;
}

static int json_u64(json_t *object, const char *key, uint64_t *out)
{
    json_t *value = json_object_get(object, key);
    if (!json_is_integer(value)) return 0;
    json_int_t number = json_integer_value(value);
    if (number <= 0) return 0;
    *out = (uint64_t)number;
    return 1;
}

static int subscriber_address(json_t *subscriber, BACNET_ADDRESS *address)
{
    json_t *ip_value = json_object_get(subscriber, "address");
    uint32_t port = 0;
    if (!json_is_string(ip_value) || !json_u32(subscriber, "port", &port)
        || port == 0u || port > UINT16_MAX) return 0;

    memset(address, 0, sizeof(*address));
    address->net = 0u;
    address->len = 0u;
    address->mac_len = 6u;
#ifdef _WIN32
    if (InetPtonA(AF_INET, json_string_value(ip_value), address->mac) != 1)
        return 0;
#else
    if (inet_pton(AF_INET, json_string_value(ip_value), address->mac) != 1)
        return 0;
#endif
    address->mac[4] = (uint8_t)(port >> 8);
    address->mac[5] = (uint8_t)port;
    return 1;
}

static int cov_value(json_t *source, BACNET_APPLICATION_DATA_VALUE *value)
{
    const char *kind;
    json_t *payload = NULL;
    const char *const supported[] = {
        "Null", "Real", "Boolean", "Unsigned", "Signed", "Text"
    };
    size_t matches = 0u;
    memset(value, 0, sizeof(*value));
    if (!json_is_object(source) || json_object_size(source) != 1u)
        return 0;

    /* serde externally-tagged enum representation:
     * {"Real": 21.5}, {"Boolean": true}, {"Null": null}, etc. */
    kind = NULL;
    for (size_t i = 0; i < sizeof(supported) / sizeof(supported[0]); ++i) {
        json_t *candidate = json_object_get(source, supported[i]);
        if (candidate) {
            kind = supported[i];
            payload = candidate;
            ++matches;
        }
    }
    if (matches != 1u || !kind) return 0;

    if (strcmp(kind, "Null") == 0) {
        if (!json_is_null(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_NULL;
        return 1;
    }
    if (strcmp(kind, "Real") == 0) {
        if (!json_is_number(payload)) return 0;
        double number = json_number_value(payload);
        if (!isfinite(number) || number > FLT_MAX || number < -FLT_MAX)
            return 0;
        value->tag = BACNET_APPLICATION_TAG_REAL;
        value->type.Real = (float)number;
        return 1;
    }
    if (strcmp(kind, "Boolean") == 0) {
        if (!json_is_boolean(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_BOOLEAN;
        value->type.Boolean = json_is_true(payload);
        return 1;
    }
    if (strcmp(kind, "Unsigned") == 0) {
        if (!json_is_integer(payload) || json_integer_value(payload) < 0
            || (uint64_t)json_integer_value(payload) > UINT32_MAX) return 0;
        value->tag = BACNET_APPLICATION_TAG_UNSIGNED_INT;
        value->type.Unsigned_Int = (uint32_t)json_integer_value(payload);
        return 1;
    }
    if (strcmp(kind, "Signed") == 0) {
        if (!json_is_integer(payload)
            || json_integer_value(payload) < INT32_MIN
            || json_integer_value(payload) > INT32_MAX) return 0;
        value->tag = BACNET_APPLICATION_TAG_SIGNED_INT;
        value->type.Signed_Int = (int32_t)json_integer_value(payload);
        return 1;
    }
    if (strcmp(kind, "Text") == 0) {
        if (!json_is_string(payload)) return 0;
        value->tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
        return characterstring_init_ansi(
            &value->type.Character_String, json_string_value(payload));
    }
    return 0;
}

static int lease_to_notification(
    json_t *lease,
    uint32_t local_device_instance,
    BACNET_ADDRESS *destination,
    BACNET_COV_DATA *notification,
    BACNET_PROPERTY_VALUE *property_value,
    int *confirmed,
    uint64_t *delivery_id)
{
    json_t *candidate = json_object_get(lease, "candidate");
    json_t *subscriber;
    json_t *object;
    json_t *property;
    json_t *value;
    uint32_t process_id, object_type, object_instance, property_id;
    uint32_t time_remaining = 0u;
    uint64_t id = 0u;
    json_t *array_index;

    if (!json_u64(lease, "delivery_id", &id)
        || !candidate || !json_is_object(candidate)) return 0;
    subscriber = json_object_get(candidate, "subscriber");
    object = json_object_get(candidate, "monitored_object");
    property = json_object_get(candidate, "monitored_property");
    value = json_object_get(candidate, "value");
    if (!subscriber || !object || !property || !value
        || !json_is_object(object) || !json_is_object(property)
        || !json_is_object(value)
        || !subscriber_address(subscriber, destination)
        || !json_u32(subscriber, "process_id", &process_id)
        || !json_u32(object, "object_type", &object_type)
        || object_type > BACNET_MAX_OBJECT
        || !json_u32(object, "instance", &object_instance)
        || object_instance > BACNET_MAX_INSTANCE
        || !json_u32(property, "property_id", &property_id)
        || !json_u32(candidate, "time_remaining_seconds", &time_remaining))
        return 0;

    json_t *confirmed_value = json_object_get(candidate, "confirmed_notifications");
    if (!json_is_boolean(confirmed_value)) return 0;
    memset(notification, 0, sizeof(*notification));
    memset(property_value, 0, sizeof(*property_value));
    notification->subscriberProcessIdentifier = process_id;
    notification->initiatingDeviceIdentifier =
        BACNET_ID_VALUE(local_device_instance, OBJECT_DEVICE);
    notification->monitoredObjectIdentifier.type = (BACNET_OBJECT_TYPE)object_type;
    notification->monitoredObjectIdentifier.instance = object_instance;
    notification->timeRemaining = time_remaining;

    property_value->propertyIdentifier = (BACNET_PROPERTY_ID)property_id;
    array_index = json_object_get(property, "array_index");
    if (array_index && !json_is_null(array_index)) {
        if (!json_is_integer(array_index) || json_integer_value(array_index) < 0
            || (uint64_t)json_integer_value(array_index) > UINT32_MAX) return 0;
        property_value->propertyArrayIndex =
            (BACNET_ARRAY_INDEX)json_integer_value(array_index);
    } else {
        property_value->propertyArrayIndex = BACNET_ARRAY_ALL;
    }
    if (!cov_value(value, &property_value->value)) return 0;
    property_value->priority = 0u;
    property_value->next = NULL;
    notification->listOfValues = property_value;
    *confirmed = json_is_true(confirmed_value);
    *delivery_id = id;
    return 1;
}

static void settle_events(avic_bacnet_telemetry_publisher *publisher)
{
    avic_bacnet_cov_transport_event_t event;
    while (avic_bacnet_cov_transport_take_event(&event)) {
        json_t *response = NULL;
        const char *action =
            event.result == AVIC_BACNET_COV_TRANSPORT_COMPLETE ? "complete" : "fail";
        if (avic_bacnet_cov_delivery_rpc(
                publisher, action, 0u, event.delivery_id, &response) == 1
            && response) {
            json_decref(response);
        }
    }
}

int avic_bacnet_cov_worker_pump(
    avic_bacnet_telemetry_publisher *publisher,
    uint32_t local_device_instance,
    uint64_t now_monotonic_ms)
{
    if (!publisher || local_device_instance > BACNET_MAX_INSTANCE) return 0;
    settle_events(publisher);
    if (claim_clock_started && now_monotonic_ms >= last_claim_ms
        && now_monotonic_ms - last_claim_ms < COV_WORKER_POLL_INTERVAL_MS)
        return 1;
    claim_clock_started = 1;
    last_claim_ms = now_monotonic_ms;

    json_t *response = NULL;
    int status = avic_bacnet_cov_delivery_rpc(
        publisher, "claim", COV_WORKER_LEASE_MS, 0u, &response);
    if (status != 1 || !response) {
        if (response) json_decref(response);
        /* A transient Station-channel failure must not terminate the BACnet
         * protocol Worker. The Station lease expires and becomes retryable. */
        return 1;
    }
    json_t *lease = json_object_get(response, "lease");
    if (json_is_null(lease)) {
        json_decref(response);
        return 1;
    }
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0u;
    int valid = json_is_object(lease)
        && lease_to_notification(
            lease, local_device_instance, &destination, &notification,
            &property_value, &confirmed, &delivery_id);
    int sent = valid && avic_bacnet_cov_transport_send(
        &destination, MESSAGE_PRIORITY_NORMAL, confirmed,
        delivery_id, &notification);
    json_decref(response);

    if (!sent) {
        json_t *failed = NULL;
        if (delivery_id != 0u
            && avic_bacnet_cov_delivery_rpc(
                publisher, "fail", 0u, delivery_id, &failed) == 1
            && failed) json_decref(failed);
    }
    return 1;
}

void avic_bacnet_cov_worker_reset(void)
{
    last_claim_ms = 0u;
    claim_clock_started = 0;
}
