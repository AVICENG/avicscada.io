#include "bacnet_client_cov_registry.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <string.h>

static BACNET_ADDRESS test_address(uint8_t last_octet)
{
    BACNET_ADDRESS address;
    memset(&address, 0, sizeof(address));
    address.net = 0u;
    address.mac_len = 6u;
    address.mac[0] = 192u;
    address.mac[1] = 0u;
    address.mac[2] = 2u;
    address.mac[3] = 10u;
    address.mac[4] = 0xBAu;
    address.mac[5] = last_octet;
    return address;
}

static BACNET_COV_DATA test_notification(
    BACNET_PROPERTY_VALUE *values,
    uint32_t process_identifier)
{
    BACNET_COV_DATA notification;
    memset(&notification, 0, sizeof(notification));
    notification.subscriberProcessIdentifier = process_identifier;
    notification.initiatingDeviceIdentifier = 1001u;
    notification.monitoredObjectIdentifier.type = OBJECT_ANALOG_INPUT;
    notification.monitoredObjectIdentifier.instance = 4u;
    notification.listOfValues = values;
    return notification;
}

static void test_property_subscription_requires_exact_source_process_object_and_property(void)
{
    const BACNET_ADDRESS source = test_address(0x01u);
    BACNET_PROPERTY_VALUE value;
    memset(&value, 0, sizeof(value));
    value.propertyIdentifier = PROP_PRESENT_VALUE;
    value.propertyArrayIndex = BACNET_ARRAY_ALL;

    BACNET_COV_DATA notification = test_notification(&value, 55u);
    (void)fprintf(stderr, "cov property: setup complete\\n"); (void)fflush(stderr);
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
    (void)fprintf(stderr, "cov property: empty registry checked\\n"); (void)fflush(stderr);

    assert(avic_bacnet_cov_client_settle(
        0, &source, 1001u, 55u, OBJECT_ANALOG_INPUT, 4u,
        1, PROP_PRESENT_VALUE, BACNET_ARRAY_ALL, 0) == 0);
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
    assert(avic_bacnet_cov_client_settle(
        1, &source, 1001u, 55u, OBJECT_ANALOG_INPUT, 4u,
        1, PROP_PRESENT_VALUE, BACNET_ARRAY_ALL, 0) == 1);
    (void)fprintf(stderr, "cov property: subscription inserted\\n"); (void)fflush(stderr);
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 1);
    (void)fprintf(stderr, "cov object: after first match\\n"); (void)fflush(stderr);
    (void)fprintf(stderr, "cov property: matching notification checked\\n"); (void)fflush(stderr);

    notification.subscriberProcessIdentifier = 56u;
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
    notification.subscriberProcessIdentifier = 55u;

    notification.initiatingDeviceIdentifier = 1002u;
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
    notification.initiatingDeviceIdentifier = 1001u;

    notification.monitoredObjectIdentifier.instance = 5u;
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
    notification.monitoredObjectIdentifier.instance = 4u;

    value.propertyIdentifier = PROP_RELIABILITY;
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
    value.propertyIdentifier = PROP_PRESENT_VALUE;

    const BACNET_ADDRESS wrong_source = test_address(0x02u);
    (void)fprintf(stderr, "cov property: mutation checks complete\\n"); (void)fflush(stderr);
    assert(avic_bacnet_cov_client_notification_matches(&wrong_source, &notification) == 0);

    value.propertyIdentifier = PROP_STATUS_FLAGS;
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 1);
    value.propertyIdentifier = PROP_PRESENT_VALUE;

    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 55u, OBJECT_ANALOG_INPUT, 4u,
        1, PROP_PRESENT_VALUE, BACNET_ARRAY_ALL, 1) == 1);
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
}

static void test_property_array_subscription_requires_matching_index(void)
{
    const BACNET_ADDRESS source = test_address(0x03u);
    BACNET_PROPERTY_VALUE value;
    memset(&value, 0, sizeof(value));
    value.propertyIdentifier = PROP_PRIORITY_ARRAY;
    value.propertyArrayIndex = 4u;
    BACNET_COV_DATA notification = test_notification(&value, 77u);

    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 77u, OBJECT_ANALOG_INPUT, 4u,
        1, PROP_PRIORITY_ARRAY, 3u, 0) == 1);
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 0);
    value.propertyArrayIndex = 3u;
    assert(avic_bacnet_cov_client_notification_matches(&source, &notification) == 1);
}

static void test_object_subscription_accepts_present_value_and_status_flags_only(void)
{
    /* Keep the complete notification graph static: this test is also built
     * with the MSVC Release ABI, where returning BACNET_COV_DATA by value
     * obscured the failing list lifetime in the old fixture. */
    static BACNET_ADDRESS source;
    static BACNET_PROPERTY_VALUE values[2];
    static BACNET_COV_DATA notification;

    memset(&source, 0, sizeof(source));
    source.mac_len = 6u;
    source.mac[0] = 192u;
    source.mac[1] = 0u;
    source.mac[2] = 2u;
    source.mac[3] = 10u;
    source.mac[4] = 0xBAu;
    source.mac[5] = 0x04u;

    bacapp_property_value_list_init(values, 2u);
    values[0].propertyIdentifier = PROP_STATUS_FLAGS;
    values[0].propertyArrayIndex = BACNET_ARRAY_ALL;
    values[1].propertyIdentifier = PROP_PRESENT_VALUE;
    values[1].propertyArrayIndex = BACNET_ARRAY_ALL;

    memset(&notification, 0, sizeof(notification));
    notification.subscriberProcessIdentifier = 88u;
    notification.initiatingDeviceIdentifier = 1001u;
    notification.monitoredObjectIdentifier.type = OBJECT_ANALOG_INPUT;
    notification.monitoredObjectIdentifier.instance = 4u;
    notification.listOfValues = values;

    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 88u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 1);
    assert(avic_bacnet_cov_client_notification_matches(
        &source, &notification) == 1);

    values[1].propertyIdentifier = PROP_RELIABILITY;
    assert(avic_bacnet_cov_client_notification_matches(
        &source, &notification) == 0);
}

static void test_multiple_property_subscriptions_share_process_and_object(void)
{
    const BACNET_ADDRESS source = test_address(0x07u);
    BACNET_PROPERTY_VALUE value;
    memset(&value, 0, sizeof(value));
    value.propertyIdentifier = PROP_RELIABILITY;
    value.propertyArrayIndex = BACNET_ARRAY_ALL;
    BACNET_COV_DATA notification = test_notification(&value, 910u);

    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 910u, OBJECT_ANALOG_INPUT, 4u,
        1, PROP_PRESENT_VALUE, BACNET_ARRAY_ALL, 0) == 1);
    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 910u, OBJECT_ANALOG_INPUT, 4u,
        1, PROP_RELIABILITY, BACNET_ARRAY_ALL, 0) == 1);
    assert(avic_bacnet_cov_client_notification_matches(
        &source, &notification) == 1);

    value.propertyIdentifier = PROP_PRIORITY_ARRAY;
    value.propertyArrayIndex = 3u;
    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 910u, OBJECT_ANALOG_INPUT, 4u,
        1, PROP_PRIORITY_ARRAY, 3u, 0) == 1);
    assert(avic_bacnet_cov_client_notification_matches(
        &source, &notification) == 1);
    value.propertyIdentifier = PROP_PRIORITY_ARRAY;
    value.propertyArrayIndex = 3u;
    assert(avic_bacnet_cov_client_notification_matches(
        &source, &notification) == 1);
}

static void test_registry_rejects_malformed_endpoints_without_consuming_capacity(void)
{
    const BACNET_ADDRESS valid = test_address(0x06u);
    BACNET_ADDRESS malformed = valid;
    BACNET_PROPERTY_VALUE value;
    memset(&value, 0, sizeof(value));
    value.propertyIdentifier = PROP_PRESENT_VALUE;
    value.propertyArrayIndex = BACNET_ARRAY_ALL;
    BACNET_COV_DATA notification = test_notification(&value, 909u);

    malformed.mac_len = (uint8_t)(MAX_MAC_LEN + 1u);
    assert(avic_bacnet_cov_client_apply(
        &malformed, 1001u, 909u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 0);
    assert(avic_bacnet_cov_client_notification_matches(
        &malformed, &notification) == 0);

    malformed = valid;
    malformed.len = 0u;
    malformed.mac_len = 0u;
    assert(avic_bacnet_cov_client_apply(
        &malformed, 1001u, 909u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 0);
    assert(avic_bacnet_cov_client_notification_matches(
        &malformed, &notification) == 0);

    malformed = valid;
    malformed.len = (uint8_t)(MAX_MAC_LEN + 1u);
    assert(avic_bacnet_cov_client_apply(
        &malformed, 1001u, 909u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 0);
    assert(avic_bacnet_cov_client_notification_matches(
        &malformed, &notification) == 0);

    assert(avic_bacnet_cov_client_apply(
        &valid, 1001u, 909u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 1);
    assert(avic_bacnet_cov_client_notification_matches(
        &valid, &notification) == 1);
}

static void test_registry_capacity_and_worker_reset(void)
{
    const BACNET_ADDRESS source = test_address(0x05u);
    assert(avic_bacnet_cov_client_apply(
        &source, 4194303u, 1u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 0);
    BACNET_PROPERTY_VALUE value;
    memset(&value, 0, sizeof(value));
    value.propertyIdentifier = PROP_PRESENT_VALUE;
    value.propertyArrayIndex = BACNET_ARRAY_ALL;
    BACNET_COV_DATA reserved_device = test_notification(&value, 1u);
    reserved_device.initiatingDeviceIdentifier = 4194303u;
    assert(avic_bacnet_cov_client_notification_matches(&source, &reserved_device) == 0);
    for (uint32_t i = 0; i < AVIC_BACNET_COV_CLIENT_CAPACITY; ++i) {
        assert(avic_bacnet_cov_client_apply(
            &source, 1001u, i, OBJECT_ANALOG_INPUT, 4u,
            0, 0u, BACNET_ARRAY_ALL, 0) == 1);
    }
    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 999u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 0);
    avic_bacnet_cov_client_reset();
    assert(avic_bacnet_cov_client_apply(
        &source, 1001u, 999u, OBJECT_ANALOG_INPUT, 4u,
        0, 0u, BACNET_ARRAY_ALL, 0) == 1);
}

int main(void)
{
    (void)fprintf(stderr, "cov registry: property subscription\n");
    (void)fflush(stderr);
    test_property_subscription_requires_exact_source_process_object_and_property();
    avic_bacnet_cov_client_reset();
    (void)fprintf(stderr, "cov registry: array subscription\n");
    (void)fflush(stderr);
    test_property_array_subscription_requires_matching_index();
    avic_bacnet_cov_client_reset();
    (void)fprintf(stderr, "cov registry: object subscription\n");
    (void)fflush(stderr);
    test_object_subscription_accepts_present_value_and_status_flags_only();
    avic_bacnet_cov_client_reset();
    (void)fprintf(stderr, "cov registry: capacity/reset\n");
    (void)fflush(stderr);
    test_multiple_property_subscriptions_share_process_and_object();
    avic_bacnet_cov_client_reset();
    test_registry_rejects_malformed_endpoints_without_consuming_capacity();
    avic_bacnet_cov_client_reset();
    test_registry_capacity_and_worker_reset();
    return 0;
}
