#include "bacnet_server_cov_lease_codec.h"

#include <limits.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#else
#include <arpa/inet.h>
#endif

#include "bacnet_server_cov_value_codec.h"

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
    json_t *address_value = json_object_get(subscriber, "address");
    uint32_t port = 0;
    const char *text = json_string_value(address_value);
    if (!text || !json_u32(subscriber, "port", &port)) return 0;

    memset(address, 0, sizeof(*address));
    if (strncmp(text, "bip://", 6u) == 0) {
        char *end = NULL;
        unsigned long network = strtoul(text + 6u, &end, 10);
        if (end == text + 6u || *end != '/' || network == 0u
            || network > 65534u || port != 0u)
            return 0;
        const char *ip_text = end + 1u;
        const char *colon = strrchr(ip_text, ':');
        char ip[16];
        if (!colon || colon == ip_text
            || (size_t)(colon - ip_text) >= sizeof(ip))
            return 0;
        size_t ip_length = (size_t)(colon - ip_text);
        memcpy(ip, ip_text, ip_length);
        ip[ip_length] = '\0';
        unsigned long udp_port = strtoul(colon + 1u, &end, 10);
        if (end == colon + 1u || *end != '\0'
            || udp_port == 0u || udp_port > UINT16_MAX)
            return 0;
        address->net = (uint16_t)network;
        address->len = 6u;
        address->mac_len = 6u;
#ifdef _WIN32
        if (InetPtonA(AF_INET, ip, address->mac) != 1)
            return 0;
#else
        if (inet_pton(AF_INET, ip, address->mac) != 1)
            return 0;
#endif
        address->mac[4] = (uint8_t)(udp_port >> 8);
        address->mac[5] = (uint8_t)udp_port;
        memcpy(address->adr, address->mac, 6u);
        return 1;
    }
    if (strncmp(text, "mstp://", 7u) == 0) {
        char *end = NULL;
        unsigned long network = strtoul(text + 7u, &end, 10);
        if (end == text + 7u || *end != '/' || network == 0u
            || network > 65534u || port != 0u)
            return 0;
        const char *mac_text = end + 1u;
        if (!*mac_text) return 0;
        unsigned long mac = strtoul(mac_text, &end, 10);
        if (end == mac_text || *end != '\0' || mac > 254u)
            return 0;
        address->net = (uint16_t)network;
        address->len = 1u;
        address->adr[0] = (uint8_t)mac;
        address->mac_len = 1u;
        address->mac[0] = (uint8_t)mac;
        return 1;
    }

    if (port == 0u || port > UINT16_MAX) return 0;
    address->net = 0u;
    address->len = 0u;
    address->mac_len = 6u;
#ifdef _WIN32
    if (InetPtonA(AF_INET, text, address->mac) != 1)
        return 0;
#else
    if (inet_pton(AF_INET, text, address->mac) != 1)
        return 0;
#endif
    address->mac[4] = (uint8_t)(port >> 8);
    address->mac[5] = (uint8_t)port;
    return 1;
}


int avic_bacnet_cov_decode_lease(
    json_t *lease,
    uint32_t local_device_instance,
    BACNET_ADDRESS *destination,
    BACNET_COV_DATA *notification,
    BACNET_PROPERTY_VALUE *property_value,
    int *confirmed,
    uint64_t *delivery_id)
{
    if (!json_is_object(lease) || !destination || !notification
        || !property_value || !confirmed || !delivery_id
        || local_device_instance > BACNET_MAX_INSTANCE)
        return 0;
    json_t *candidate = json_object_get(lease, "candidate");
    json_t *subscriber;
    json_t *object;
    json_t *property;
    json_t *value;
    uint32_t process_id, object_type, object_instance, property_id;
    uint32_t time_remaining = 0u;
    uint64_t id = 0u;
    json_t *array_index;

    /* Preserve the Station-issued ID as soon as it is trustworthy. If
     * the remainder of the lease is malformed, the Worker can still return
     * this exact lease through the retryable failed-settlement RPC instead
     * of abandoning an in-flight delivery until lease expiry. */
    if (!json_u64(lease, "delivery_id", &id) || id == 0u) return 0;
    *delivery_id = id;
    if (!candidate || !json_is_object(candidate)) return 0;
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
    if (!avic_bacnet_cov_decode_value(value, &property_value->value)) return 0;
    property_value->priority = 0u;
    property_value->next = NULL;
    notification->listOfValues = property_value;
    *confirmed = json_is_true(confirmed_value);
    *delivery_id = id;
    return 1;
}

