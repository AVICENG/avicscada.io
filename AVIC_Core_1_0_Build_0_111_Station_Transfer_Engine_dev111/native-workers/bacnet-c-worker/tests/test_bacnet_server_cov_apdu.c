#include "bacnet_server_cov_apdu.h"

/* Keep regression assertions active in Release/NDEBUG CI builds. */
#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacdef.h"
#include "bacnet/apdu.h"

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

static void test_subscribe_cov_property_cancellation_round_trip(void)
{
    BACNET_SUBSCRIBE_COV_DATA input;
    avic_bacnet_cov_subscribe_request_t output;
    uint8_t apdu[128];
    int length;

    memset(&input, 0, sizeof(input));
    input.subscriberProcessIdentifier = 0xabcdef01u;
    input.monitoredObjectIdentifier.type = OBJECT_ANALOG_VALUE;
    input.monitoredObjectIdentifier.instance = 9u;
    input.covSubscribeToProperty = true;
    input.cancellationRequest = true;
    input.monitoredProperty.property_identifier = PROP_PRESENT_VALUE;
    input.monitoredProperty.property_array_index = BACNET_ARRAY_ALL;

    length = cov_subscribe_property_service_request_encode(
        apdu, sizeof(apdu), &input);
    assert(length > 0);
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_PROPERTY, apdu, (size_t)length, &output)
        == AVIC_BACNET_COV_APDU_OK);
    assert(output.cancellation == 1);
    assert(output.subscriber_process_id == input.subscriberProcessIdentifier);
    assert(output.object_type == OBJECT_ANALOG_VALUE);
    assert(output.object_instance == 9u);
    assert(output.property_id == PROP_PRESENT_VALUE);
    assert(output.has_array_index == 0);
    assert(output.lifetime_seconds == 0u);
}

static void remove_confirmed_notifications_field(uint8_t *apdu, int *length)
{
    size_t flag_offset = SIZE_MAX;
    assert(apdu != NULL && length != NULL && *length > 1);
    /* Context BOOLEAN [2] is a tag header plus one contents octet. */
    for (size_t i = 0u; i + 1u < (size_t)*length; ++i) {
        if (apdu[i] == 0x29u && apdu[i + 1u] == 0x01u) {
            flag_offset = i;
            break;
        }
    }
    assert(flag_offset != SIZE_MAX);
    memmove(apdu + flag_offset, apdu + flag_offset + 2u,
        (size_t)*length - flag_offset - 2u);
    *length -= 2;
}

static void test_object_subscription_lifetime_without_confirmed_flag_is_rejected(void)
{
    BACNET_SUBSCRIBE_COV_DATA input;
    avic_bacnet_cov_subscribe_request_t output;
    uint8_t apdu[128];
    int length;

    memset(&input, 0, sizeof(input));
    input.subscriberProcessIdentifier = 32u;
    input.monitoredObjectIdentifier.type = OBJECT_ANALOG_INPUT;
    input.monitoredObjectIdentifier.instance = 10u;
    input.issueConfirmedNotifications = true;
    input.lifetime = 120u;

    length = cov_subscribe_service_request_encode(apdu, sizeof(apdu), &input);
    assert(length > 0);
    remove_confirmed_notifications_field(apdu, &length);
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_OBJECT, apdu, (size_t)length, &output)
        == AVIC_BACNET_COV_APDU_INVALID_ENCODING);
}

static void test_property_subscription_lifetime_without_confirmed_flag_is_rejected(void)
{
    BACNET_SUBSCRIBE_COV_DATA input;
    avic_bacnet_cov_subscribe_request_t output;
    uint8_t apdu[128];
    int length;
    memset(&input, 0, sizeof(input));
    input.subscriberProcessIdentifier = 31u;
    input.monitoredObjectIdentifier.type = OBJECT_ANALOG_VALUE;
    input.monitoredObjectIdentifier.instance = 9u;
    input.issueConfirmedNotifications = true;
    input.lifetime = 120u;
    input.covSubscribeToProperty = true;
    input.monitoredProperty.property_identifier = PROP_PRESENT_VALUE;
    input.monitoredProperty.property_array_index = BACNET_ARRAY_ALL;

    length = cov_subscribe_property_service_request_encode(
        apdu, sizeof(apdu), &input);
    assert(length > 0);

    /* Remove both BOOLEAN [2] bytes while preserving lifetime [3]. */
    remove_confirmed_notifications_field(apdu, &length);

    /* Niagara requires [2] for a non-cancellation request that supplies
     * lifetime [3]; do not silently reinterpret this wire form. */
    assert(avic_bacnet_cov_decode_subscribe(
        AVIC_BACNET_COV_SUBSCRIBE_PROPERTY, apdu, (size_t)length, &output)
        == AVIC_BACNET_COV_APDU_INVALID_ENCODING);
}

static void test_cov_notification_apdu_encode_round_trip(void)
{
    BACNET_COV_DATA *input = calloc(1u, sizeof(*input));
    BACNET_PROPERTY_VALUE *input_value = calloc(1u, sizeof(*input_value));
    BACNET_COV_DATA *decoded = calloc(1u, sizeof(*decoded));
    BACNET_PROPERTY_VALUE *decoded_value = calloc(1u, sizeof(*decoded_value));
    uint8_t apdu[256];
    int length;
    int service_offset;
    int service_length;

    assert(input && input_value && decoded && decoded_value);
    input->subscriberProcessIdentifier = 0x10203040u;
    input->initiatingDeviceIdentifier = 1234u;
    input->monitoredObjectIdentifier.type = OBJECT_ANALOG_INPUT;
    input->monitoredObjectIdentifier.instance = 17u;
    input->timeRemaining = 45u;
    input_value->propertyIdentifier = PROP_PRESENT_VALUE;
    input_value->propertyArrayIndex = BACNET_ARRAY_ALL;
    input_value->value.tag = BACNET_APPLICATION_TAG_REAL;
    input_value->value.type.Real = 21.75f;
    input_value->next = NULL;
    input->listOfValues = input_value;

    length = avic_bacnet_cov_encode_notification(
        apdu, sizeof(apdu), 0, 0, input);
    assert(length > 2);
    assert(apdu[0] == PDU_TYPE_UNCONFIRMED_SERVICE_REQUEST);
    assert(apdu[1] == SERVICE_UNCONFIRMED_COV_NOTIFICATION);
    service_offset = 2;

    memset(decoded, 0, sizeof(*decoded));
    memset(decoded_value, 0, sizeof(*decoded_value));
    decoded->listOfValues = decoded_value;
    service_length = cov_notify_decode_service_request(
        apdu + service_offset, (unsigned)(length - service_offset), decoded);
    assert(service_length == length - service_offset);
    assert(decoded->subscriberProcessIdentifier == input->subscriberProcessIdentifier);
    assert(decoded->initiatingDeviceIdentifier == input->initiatingDeviceIdentifier);
    assert(decoded->monitoredObjectIdentifier.type == OBJECT_ANALOG_INPUT);
    assert(decoded->monitoredObjectIdentifier.instance == 17u);
    assert(decoded->timeRemaining == 45u);
    assert(decoded_value->propertyIdentifier == PROP_PRESENT_VALUE);
    assert(decoded_value->value.tag == BACNET_APPLICATION_TAG_REAL);
    assert(decoded_value->value.type.Real > 21.74f
        && decoded_value->value.type.Real < 21.76f);

    length = avic_bacnet_cov_encode_notification(
        apdu, sizeof(apdu), 1, 23u, input);
    assert(length > 4);
    assert(apdu[0] == PDU_TYPE_CONFIRMED_SERVICE_REQUEST);
    assert(apdu[2] == 23u);
    assert(apdu[3] == SERVICE_CONFIRMED_COV_NOTIFICATION);
    memset(decoded, 0, sizeof(*decoded));
    memset(decoded_value, 0, sizeof(*decoded_value));
    decoded->listOfValues = decoded_value;
    service_length = cov_notify_decode_service_request(
        apdu + 4, (unsigned)(length - 4), decoded);
    assert(service_length == length - 4);
    assert(decoded->subscriberProcessIdentifier == input->subscriberProcessIdentifier);
    assert(decoded_value->propertyIdentifier == PROP_PRESENT_VALUE);
    assert(decoded_value->value.tag == BACNET_APPLICATION_TAG_REAL);
    assert(decoded_value->value.type.Real > 21.74f
        && decoded_value->value.type.Real < 21.76f);
    assert(avic_bacnet_cov_encode_notification(
        apdu, sizeof(apdu), 1, 0u, input) == 0);
    assert(avic_bacnet_cov_encode_notification(
        apdu, 4u, 1, 23u, input) == 0);
    assert(avic_bacnet_cov_encode_notification(
        apdu, 2u, 0, 0u, input) == 0);
    assert(avic_bacnet_cov_encode_notification(
        apdu, 1u, 0, 0u, input) == 0);
    assert(avic_bacnet_cov_encode_notification(
        NULL, sizeof(apdu), 0, 0u, input) == 0);
    free(decoded_value);
    free(decoded);
    free(input_value);
    free(input);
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
    test_subscribe_cov_property_cancellation_round_trip();
    test_property_subscription_lifetime_without_confirmed_flag_is_rejected();
    test_object_subscription_lifetime_without_confirmed_flag_is_rejected();
    test_cov_notification_apdu_encode_round_trip();
    test_rejects_trailing_data_and_invalid_arguments();
    puts("BACnet COV APDU tests: PASS");
    return 0;
}
