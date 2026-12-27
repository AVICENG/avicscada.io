#include "bacnet_client_cov_registry.h"

#include <string.h>

typedef struct {
    int active;
    BACNET_ADDRESS target;
    uint32_t device_instance;
    uint32_t process_identifier;
    uint32_t object_type;
    uint32_t object_instance;
    uint32_t property_identifier;
    uint32_t array_index;
    int property_subscription;
} cov_client_subscription_t;

static cov_client_subscription_t subscriptions[AVIC_BACNET_COV_CLIENT_CAPACITY];

static int address_is_well_formed(const BACNET_ADDRESS *address)
{
    return address != NULL &&
        address->len <= MAX_MAC_LEN &&
        address->mac_len <= MAX_MAC_LEN &&
        (address->len != 0u || address->mac_len != 0u);
}

static int same_address(const BACNET_ADDRESS *a, const BACNET_ADDRESS *b)
{
    if (!address_is_well_formed(a) || !address_is_well_formed(b)) return 0;
    return a->net == b->net && a->len == b->len &&
        a->mac_len == b->mac_len &&
        memcmp(a->adr, b->adr, a->len) == 0 &&
        memcmp(a->mac, b->mac, a->mac_len) == 0;
}

static int same_key(
    const cov_client_subscription_t *subscription,
    const BACNET_ADDRESS *target,
    uint32_t device_instance,
    uint32_t process_identifier,
    uint32_t object_type,
    uint32_t object_instance,
    int property_subscription,
    uint32_t property_identifier,
    uint32_t array_index)
{
    if (!subscription || !subscription->active ||
        !same_address(&subscription->target, target) ||
        subscription->device_instance != device_instance ||
        subscription->process_identifier != process_identifier ||
        subscription->object_type != object_type ||
        subscription->object_instance != object_instance ||
        subscription->property_subscription != property_subscription)
        return 0;
    if (!property_subscription) return 1;
    return subscription->property_identifier == property_identifier &&
        subscription->array_index == array_index;
}

int avic_bacnet_cov_client_settle(
    int simple_ack_received,
    const BACNET_ADDRESS *target,
    uint32_t device_instance,
    uint32_t process_identifier,
    uint32_t object_type,
    uint32_t object_instance,
    int property_subscription,
    uint32_t property_identifier,
    uint32_t array_index,
    int unsubscribe)
{
    /* A transport result other than a correlated SimpleACK must never
     * activate or remove the notification admission record. */
    if (!simple_ack_received) return 0;
    return avic_bacnet_cov_client_apply(
        target, device_instance, process_identifier, object_type,
        object_instance, property_subscription, property_identifier,
        array_index, unsubscribe);
}

void avic_bacnet_cov_client_reset(void)
{
    memset(subscriptions, 0, sizeof(subscriptions));
}

int avic_bacnet_cov_client_apply(
    const BACNET_ADDRESS *target,
    uint32_t device_instance,
    uint32_t process_identifier,
    uint32_t object_type,
    uint32_t object_instance,
    int property_subscription,
    uint32_t property_identifier,
    uint32_t array_index,
    int unsubscribe)
{
    cov_client_subscription_t *match = NULL;
    cov_client_subscription_t *free_slot = NULL;
    if (!address_is_well_formed(target) ||
        device_instance > (uint32_t)BACNET_MAX_INSTANCE - 1u ||
        object_type >= 64u ||
        object_instance > (uint32_t)BACNET_MAX_INSTANCE ||
        (property_subscription != 0 && property_subscription != 1))
        return 0;

    for (unsigned i = 0; i < AVIC_BACNET_COV_CLIENT_CAPACITY; ++i) {
        cov_client_subscription_t *subscription = &subscriptions[i];
        if (same_key(subscription, target, device_instance, process_identifier,
                object_type, object_instance, property_subscription,
                property_identifier, array_index)) {
            match = subscription;
            break;
        }
        if (!subscription->active && !free_slot) free_slot = subscription;
    }

    if (unsubscribe) {
        if (match) memset(match, 0, sizeof(*match));
        return 1;
    }
    if (!match) match = free_slot;
    if (!match) return 0;

    memset(match, 0, sizeof(*match));
    match->active = 1;
    match->target = *target;
    match->device_instance = device_instance;
    match->process_identifier = process_identifier;
    match->object_type = object_type;
    match->object_instance = object_instance;
    match->property_identifier = property_identifier;
    match->array_index = array_index;
    match->property_subscription = property_subscription;
    return 1;
}

int avic_bacnet_cov_client_notification_matches(
    const BACNET_ADDRESS *source,
    const BACNET_COV_DATA *notification)
{
    if (!address_is_well_formed(source) || !notification ||
        notification->initiatingDeviceIdentifier > (uint32_t)BACNET_MAX_INSTANCE - 1u ||
        (uint32_t)notification->monitoredObjectIdentifier.type >= 64u ||
        notification->monitoredObjectIdentifier.instance > (uint32_t)BACNET_MAX_INSTANCE ||
        !notification->listOfValues)
        return 0;

    const uint32_t device_instance = notification->initiatingDeviceIdentifier;
    const uint32_t object_type = (uint32_t)notification->monitoredObjectIdentifier.type;
    const uint32_t object_instance = notification->monitoredObjectIdentifier.instance;

    for (unsigned i = 0; i < AVIC_BACNET_COV_CLIENT_CAPACITY; ++i) {
        const cov_client_subscription_t *subscription = &subscriptions[i];
        if (!subscription->active ||
            !same_address(&subscription->target, source) ||
            subscription->device_instance != device_instance ||
            subscription->process_identifier != notification->subscriberProcessIdentifier ||
            subscription->object_type != object_type ||
            subscription->object_instance != object_instance)
            continue;

        int saw_allowed_property = 0;
        int subscription_matches = 1;
        for (const BACNET_PROPERTY_VALUE *property = notification->listOfValues;
             property; property = property->next) {
            const uint32_t property_id = (uint32_t)property->propertyIdentifier;
            const uint32_t array_index = (uint32_t)property->propertyArrayIndex;
            if (property_id == PROP_STATUS_FLAGS &&
                property->propertyArrayIndex == BACNET_ARRAY_ALL) {
                saw_allowed_property = 1;
                continue;
            }
            if (subscription->property_subscription) {
                if (property_id != subscription->property_identifier ||
                    (subscription->array_index != BACNET_ARRAY_ALL &&
                        array_index != subscription->array_index)) {
                    subscription_matches = 0;
                    break;
                }
                saw_allowed_property = 1;
                continue;
            }
            if (property_id != PROP_PRESENT_VALUE ||
                property->propertyArrayIndex != BACNET_ARRAY_ALL) {
                subscription_matches = 0;
                break;
            }
            saw_allowed_property = 1;
        }
        if (subscription_matches && saw_allowed_property) return 1;
    }
    return 0;
}
