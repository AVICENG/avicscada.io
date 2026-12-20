#include "bacnet_server_cov_apdu.h"

/* Keep regression assertions active in Release/NDEBUG CI builds. */
#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "bacnet/bacdef.h"

static void test_subscribe_cov_round_trip(void)
{
    BACNET_SUBSCRIBE_COV_DATA input;
    avic_bacnet_cov_subscribe_request_t output;
    uint8_t apdu[128];
    int length;

    memset(&input, 0, sizeof(input));
    input.subscriberProcessIdentifier = 0x10203040u;
    input.monitoredObjectIdentifier.type = OBJECT_ANALOG_INPUT;
    input.monitoredObjectIdentifier.instance = 17u;
    input.issueConfirmedNotifications = true;
    input.lifetime = 300u;
    input.cancellationRequest = false;

    length = cov_subscribe_service_request_encode(apdu, sizeof(apdu), &input);
    assert(length > 0);
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_OBJECT, apdu, (size_t)length, &output)
        == AVIC_BACNET_COV_APDU_OK);
    assert(output.kind == AVIC_BACNET_COV_SUBSCRIBE_OBJECT);
    assert(output.subscriber_process_id == input.subscriberProcessIdentifier);
    assert(output.object_type == OBJECT_ANALOG_INPUT);
    assert(output.object_instance == 17u);
    assert(output.confirmed_notifications == 1);
    assert(output.lifetime_seconds == 300u);
    assert(output.cancellation == 0);
}

static void test_subscribe_cov_cancellation_round_trip(void)
{
    BACNET_SUBSCRIBE_COV_DATA input;
    avic_bacnet_cov_subscribe_request_t output;
    uint8_t apdu[128];
    int length;

    memset(&input, 0, sizeof(input));
    input.subscriberProcessIdentifier = 9u;
    input.monitoredObjectIdentifier.type = OBJECT_BINARY_VALUE;
    input.monitoredObjectIdentifier.instance = 2u;
    input.cancellationRequest = true;

    length = cov_subscribe_service_request_encode(apdu, sizeof(apdu), &input);
    assert(length > 0);
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_OBJECT, apdu, (size_t)length, &output)
        == AVIC_BACNET_COV_APDU_OK);
    assert(output.cancellation == 1);
}

static void test_subscribe_cov_property_round_trip(void)
{
    BACNET_SUBSCRIBE_COV_DATA input;
    avic_bacnet_cov_subscribe_request_t output;
    uint8_t apdu[128];
    int length;

    memset(&input, 0, sizeof(input));
    input.subscriberProcessIdentifier = 77u;
    input.monitoredObjectIdentifier.type = OBJECT_ANALOG_VALUE;
    input.monitoredObjectIdentifier.instance = 42u;
    input.issueConfirmedNotifications = true;
    input.lifetime = 120u;
    input.covSubscribeToProperty = true;
    input.monitoredProperty.property_identifier = PROP_PRESENT_VALUE;
    input.monitoredProperty.property_array_index = BACNET_ARRAY_ALL;
    input.covIncrementPresent = true;
    input.covIncrement = 0.25f;

    length = cov_subscribe_property_service_request_encode(
        apdu, sizeof(apdu), &input);
    assert(length > 0);
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_PROPERTY, apdu, (size_t)length, &output)
        == AVIC_BACNET_COV_APDU_OK);
    assert(output.kind == AVIC_BACNET_COV_SUBSCRIBE_PROPERTY);
    assert(output.subscriber_process_id == 77u);
    assert(output.object_type == OBJECT_ANALOG_VALUE);
    assert(output.object_instance == 42u);
    assert(output.property_id == PROP_PRESENT_VALUE);
    assert(output.has_array_index == 0);
    assert(output.has_cov_increment == 1);
    assert(output.cov_increment > 0.249f && output.cov_increment < 0.251f);
}

static void test_rejects_trailing_data_and_invalid_arguments(void)
{
    BACNET_SUBSCRIBE_COV_DATA input;
    avic_bacnet_cov_subscribe_request_t output;
    uint8_t apdu[128];
    int length;

    memset(&input, 0, sizeof(input));
    input.subscriberProcessIdentifier = 1u;
    input.monitoredObjectIdentifier.type = OBJECT_ANALOG_INPUT;
    input.monitoredObjectIdentifier.instance = 1u;
    input.issueConfirmedNotifications = false;
    input.lifetime = 10u;
    length = cov_subscribe_service_request_encode(apdu, sizeof(apdu), &input);
    assert(length > 0);
    apdu[length++] = 0xffu;
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_OBJECT, apdu, (size_t)length, &output)
        == AVIC_BACNET_COV_APDU_TRAILING_DATA);
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_OBJECT, NULL, 0u, &output)
        == AVIC_BACNET_COV_APDU_INVALID_ARGUMENT);
}

int main(void)
{
    test_subscribe_cov_round_trip();
    test_subscribe_cov_cancellation_round_trip();
    test_subscribe_cov_property_round_trip();
    test_rejects_trailing_data_and_invalid_arguments();
    puts("BACnet COV APDU tests: PASS");
    return 0;
}
