#include "bacnet_server_cov_lease_codec.h"
#include "bacnet_server_cov_value_codec.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <string.h>

static json_t *parse(const char *text)
{
    json_error_t error;
    json_t *value = json_loads(text, 0, &error);
    assert(value != NULL);
    return value;
}

static void test_station_lease_to_confirmed_cov_notification(void)
{
    json_t *lease = parse(
        "{\"delivery_id\":41,\"candidate\":{"
        "\"subscriber\":{\"address\":\"127.0.0.1\",\"port\":47808,\"process_id\":77},"
        "\"monitored_object\":{\"object_type\":0,\"instance\":12},"
        "\"monitored_property\":{\"property_id\":85,\"array_index\":null},"
        "\"confirmed_notifications\":true,"
        "\"time_remaining_seconds\":30,"
        "\"source_revision\":9,"
        "\"value\":{\"Real\":21.5}}}");
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0;

    assert(avic_bacnet_cov_decode_lease(
        lease, 1234u, &destination, &notification, &property_value,
        &confirmed, &delivery_id) == 1);
    assert(delivery_id == 41u);
    assert(confirmed == 1);
    assert(destination.mac_len == 6u);
    assert(destination.mac[0] == 127u && destination.mac[1] == 0u
        && destination.mac[2] == 0u && destination.mac[3] == 1u);
    assert(destination.mac[4] == 0xbau && destination.mac[5] == 0xc0u);
    assert(notification.subscriberProcessIdentifier == 77u);
    assert(notification.initiatingDeviceIdentifier
        == BACNET_ID_VALUE(1234u, OBJECT_DEVICE));
    assert(notification.monitoredObjectIdentifier.type == OBJECT_ANALOG_INPUT);
    assert(notification.monitoredObjectIdentifier.instance == 12u);
    assert(notification.timeRemaining == 30u);
    assert(notification.listOfValues == &property_value);
    assert(property_value.propertyIdentifier == PROP_PRESENT_VALUE);
    assert(property_value.propertyArrayIndex == BACNET_ARRAY_ALL);
    assert(property_value.value.tag == BACNET_APPLICATION_TAG_REAL);
    assert(property_value.value.type.Real > 21.49f
        && property_value.value.type.Real < 21.51f);
    json_decref(lease);
}

static void test_station_lease_to_routed_bacnet_ip_cov_notification(void)
{
    json_t *lease = parse(
        "{\"delivery_id\":45,\"candidate\":{"
        "\"subscriber\":{\"address\":\"bip://2001/192.0.2.42:47808\",\"port\":0,\"process_id\":79},"
        "\"monitored_object\":{\"object_type\":0,\"instance\":14},"
        "\"monitored_property\":{\"property_id\":85,\"array_index\":null},"
        "\"confirmed_notifications\":true,"
        "\"time_remaining_seconds\":30,"
        "\"source_revision\":11,"
        "\"value\":{\"Real\":23.5}}}");
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0;

    assert(avic_bacnet_cov_decode_lease(
        lease, 1234u, &destination, &notification, &property_value,
        &confirmed, &delivery_id) == 1);
    assert(delivery_id == 45u);
    assert(confirmed == 1);
    assert(destination.net == 2001u);
    assert(destination.len == 6u);
    assert(destination.adr[0] == 192u && destination.adr[1] == 0u
        && destination.adr[2] == 2u && destination.adr[3] == 42u);
    assert(destination.mac_len == 6u);
    assert(destination.mac[0] == 192u && destination.mac[1] == 0u
        && destination.mac[2] == 2u && destination.mac[3] == 42u);
    assert(destination.mac[4] == 0xbau && destination.mac[5] == 0xc0u);
    assert(notification.subscriberProcessIdentifier == 79u);
    assert(notification.monitoredObjectIdentifier.instance == 14u);
    assert(property_value.value.tag == BACNET_APPLICATION_TAG_REAL);
    json_decref(lease);
}

static void test_station_lease_to_mstp_cov_notification(void)
{
    json_t *lease = parse(
        "{\"delivery_id\":44,\"candidate\":{"
        "\"subscriber\":{\"address\":\"mstp://2001/42\",\"port\":0,\"process_id\":78},"
        "\"monitored_object\":{\"object_type\":0,\"instance\":13},"
        "\"monitored_property\":{\"property_id\":85,\"array_index\":null},"
        "\"confirmed_notifications\":true,"
        "\"time_remaining_seconds\":30,"
        "\"source_revision\":10,"
        "\"value\":{\"Real\":22.5}}}");
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0;

    assert(avic_bacnet_cov_decode_lease(
        lease, 1234u, &destination, &notification, &property_value,
        &confirmed, &delivery_id) == 1);
    assert(delivery_id == 44u);
    assert(confirmed == 1);
    assert(destination.net == 2001u);
    assert(destination.len == 1u);
    assert(destination.adr[0] == 42u);
    assert(destination.mac_len == 1u);
    assert(destination.mac[0] == 42u);
    assert(notification.subscriberProcessIdentifier == 78u);
    assert(notification.monitoredObjectIdentifier.instance == 13u);
    assert(property_value.value.tag == BACNET_APPLICATION_TAG_REAL);
    json_decref(lease);
}

static void test_station_lease_to_mstp_slave_cov_notification(void)
{
    json_t *lease = parse(
        "{\"delivery_id\":46,\"candidate\":{"
        "\"subscriber\":{\"address\":\"mstp://2001/200\",\"port\":0,\"process_id\":80},"
        "\"monitored_object\":{\"object_type\":0,\"instance\":15},"
        "\"monitored_property\":{\"property_id\":85,\"array_index\":null},"
        "\"confirmed_notifications\":true,"
        "\"time_remaining_seconds\":30,"
        "\"source_revision\":12,"
        "\"value\":{\"Real\":24.5}}}");
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0;

    assert(avic_bacnet_cov_decode_lease(
        lease, 1234u, &destination, &notification, &property_value,
        &confirmed, &delivery_id) == 1);
    assert(delivery_id == 46u);
    assert(confirmed == 1);
    assert(destination.net == 2001u);
    assert(destination.len == 1u);
    assert(destination.adr[0] == 200u);
    assert(destination.mac_len == 1u);
    assert(destination.mac[0] == 200u);
    assert(notification.subscriberProcessIdentifier == 80u);
    assert(notification.monitoredObjectIdentifier.instance == 15u);
    assert(property_value.value.tag == BACNET_APPLICATION_TAG_REAL);
    json_decref(lease);
}

static void test_mstp_slave_cov_mac_boundary_values(void)
{
    const unsigned accepted_macs[] = {128u, 254u};
    for (size_t index = 0u;
         index < sizeof(accepted_macs) / sizeof(accepted_macs[0]);
         ++index) {
        char lease_json[768];
        const unsigned mac = accepted_macs[index];
        const int length = snprintf(
            lease_json, sizeof(lease_json),
            "{\\"delivery_id\\":%u,\\"candidate\\":{"
            "\\"subscriber\\":{\\"address\\":\\"mstp://2001/%u\\",\\"port\\":0,\\"process_id\\":81},"
            "\\"monitored_object\\":{\\"object_type\\":0,\\"instance\\":16},"
            "\\"monitored_property\\":{\\"property_id\\":85,\\"array_index\\":null},"
            "\\"confirmed_notifications\\":true,"
            "\\"time_remaining_seconds\\":30,"
            "\\"source_revision\\":13,"
            "\\"value\\":{\\"Real\\":25.5}}}",
            47u + (unsigned)index, mac);
        assert(length > 0 && (size_t)length < sizeof(lease_json));
        json_t *lease = parse(lease_json);
        BACNET_ADDRESS destination;
        BACNET_COV_DATA notification;
        BACNET_PROPERTY_VALUE property_value;
        int confirmed = 0;
        uint64_t delivery_id = 0u;

        assert(avic_bacnet_cov_decode_lease(
            lease, 1234u, &destination, &notification, &property_value,
            &confirmed, &delivery_id) == 1);
        assert(destination.net == 2001u);
        assert(destination.len == 1u && destination.adr[0] == mac);
        assert(destination.mac_len == 1u && destination.mac[0] == mac);
        assert(confirmed == 1);
        assert(delivery_id == 47u + (uint64_t)index);
        json_decref(lease);
    }

    json_t *reserved = parse(
        "{\\"delivery_id\\":49,\\"candidate\\":{"
        "\\"subscriber\\":{\\"address\\":\\"mstp://2001/255\\",\\"port\\":0,\\"process_id\\":82},"
        "\\"monitored_object\\":{\\"object_type\\":0,\\"instance\\":17},"
        "\\"monitored_property\\":{\\"property_id\\":85,\\"array_index\\":null},"
        "\\"confirmed_notifications\\":true,"
        "\\"time_remaining_seconds\\":30,"
        "\\"source_revision\\":14,"
        "\\"value\\":{\\"Real\\":26.5}}}");
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0u;

    assert(avic_bacnet_cov_decode_lease(
        reserved, 1234u, &destination, &notification, &property_value,
        &confirmed, &delivery_id) == 0);
    assert(delivery_id == 49u);
    json_decref(reserved);
}

static void test_malformed_lease_preserves_delivery_id_for_failure(void)
{
    json_t *lease = parse(
        "{\"delivery_id\":42,\"candidate\":{"
        "\"subscriber\":{\"address\":\"127.0.0.1\",\"port\":47808,\"process_id\":77},"
        "\"monitored_object\":{\"object_type\":0,\"instance\":12},"
        "\"monitored_property\":{\"property_id\":85,\"array_index\":null},"
        "\"confirmed_notifications\":false,"
        "\"time_remaining_seconds\":30,"
        "\"value\":{\"Unsupported\":1}}}");
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0;

    assert(avic_bacnet_cov_decode_lease(
        lease, 1234u, &destination, &notification, &property_value,
        &confirmed, &delivery_id) == 0);
    assert(delivery_id == 42u);
    json_decref(lease);
}

static void test_all_canonical_rust_tagged_value_kinds(void)
{
    struct {
        const char *json;
        BACNET_APPLICATION_TAG tag;
    } cases[] = {
        {"{\"kind\":\"null\",\"value\":null}", BACNET_APPLICATION_TAG_NULL},
        {"{\"kind\":\"real\",\"value\":21.5}", BACNET_APPLICATION_TAG_REAL},
        {"{\"kind\":\"boolean\",\"value\":true}", BACNET_APPLICATION_TAG_BOOLEAN},
        {"{\"kind\":\"unsigned\",\"value\":123}", BACNET_APPLICATION_TAG_UNSIGNED_INT},
        {"{\"kind\":\"signed\",\"value\":-12}", BACNET_APPLICATION_TAG_SIGNED_INT},
        {"{\"kind\":\"text\",\"value\":\"COV text\"}", BACNET_APPLICATION_TAG_CHARACTER_STRING},
    };
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
        json_t *source = parse(cases[i].json);
        BACNET_APPLICATION_DATA_VALUE value;
        assert(avic_bacnet_cov_decode_value(source, &value) == 1);
        assert(value.tag == cases[i].tag);
        json_decref(source);
    }
}

static void test_reject_invalid_subscriber_endpoint(void)
{
    json_t *lease = parse(
        "{\"delivery_id\":43,\"candidate\":{"
        "\"subscriber\":{\"address\":\"not-an-ip\",\"port\":47808,\"process_id\":77},"
        "\"monitored_object\":{\"object_type\":0,\"instance\":12},"
        "\"monitored_property\":{\"property_id\":85,\"array_index\":null},"
        "\"confirmed_notifications\":false,"
        "\"time_remaining_seconds\":0,"
        "\"value\":{\"Boolean\":true}}}");
    BACNET_ADDRESS destination;
    BACNET_COV_DATA notification;
    BACNET_PROPERTY_VALUE property_value;
    int confirmed = 0;
    uint64_t delivery_id = 0;

    assert(avic_bacnet_cov_decode_lease(
        lease, 1234u, &destination, &notification, &property_value,
        &confirmed, &delivery_id) == 0);
    assert(delivery_id == 43u);
    json_decref(lease);
}

int main(void)
{
    test_station_lease_to_confirmed_cov_notification();
    test_station_lease_to_mstp_cov_notification();
    test_station_lease_to_mstp_slave_cov_notification();
    test_mstp_slave_cov_mac_boundary_values();
    test_station_lease_to_routed_bacnet_ip_cov_notification();
    test_malformed_lease_preserves_delivery_id_for_failure();
    test_all_canonical_rust_tagged_value_kinds();
    test_reject_invalid_subscriber_endpoint();
    puts("BACnet COV lease codec tests passed");
    return 0;
}
