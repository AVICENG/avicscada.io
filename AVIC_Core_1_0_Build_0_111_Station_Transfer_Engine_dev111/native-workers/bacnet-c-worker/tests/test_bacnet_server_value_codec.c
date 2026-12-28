#include "bacnet_server_value_codec.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacapp.h"

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "%s:%d: check failed: %s\\n", __FILE__, __LINE__, #condition); \
        return 0; \
    } \
} while (0)

static int encode_json(const char *json, uint8_t *buffer, size_t capacity)
{
    json_error_t error;
    json_t *value = json_loads(json, 0, &error);
    int length;
    if (!value) {
        fprintf(stderr, "invalid test JSON at line %d: %s\\n", error.line, error.text);
        return -1;
    }
    length = avic_bacnet_server_encode_read_value(value, buffer, capacity);
    json_decref(value);
    return length;
}

/* C is deliberately a byte transport for Schedule/Calendar properties.
 * All BACnet ASN.1 semantics are serialized by the Rust Station. */
static int test_rust_encoded_property_passthrough(void)
{
    uint8_t buffer[MAX_APDU];
    static const uint8_t expected[] = { 0x0e, 0xb4, 6, 30, 15, 25, 0x11, 0x0f };
    int length = encode_json(
        "{\\"kind\\":\\"bacnet_encoded_property\\",\\"value\\":\\"0eb4061e0f19110f\\"}",
        buffer, sizeof(buffer));
    CHECK(length == (int)sizeof(expected));
    CHECK(memcmp(buffer, expected, sizeof(expected)) == 0);
    CHECK(encode_json(
        "{\\"kind\\":\\"bacnet_encoded_property\\",\\"value\\":\\"0xz1\\"}",
        buffer, sizeof(buffer)) < 0);
    CHECK(encode_json(
        "{\\"kind\\":\\"bacnet_encoded_property\\",\\"value\\":\\"abc\\"}",
        buffer, sizeof(buffer)) < 0);
    return 1;
}

static int test_date_time_round_trip(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_DATE_TIME decoded = { 0 };
    const char *json =
        "{\\"kind\\":\\"date_time\\",\\"value\\":{"
        "\\"date\\":{\\"year\\":126,\\"month\\":12,\\"day\\":19,\\"weekday\\":6},"
        "\\"time\\":{\\"hour\\":14,\\"minute\\":35,\\"second\\":42,\\"hundredths\\":25}}}";
    int length = encode_json(json, buffer, sizeof(buffer));
    CHECK(length > 0);
    CHECK(bacnet_datetime_decode(buffer, (uint32_t)length, &decoded) == length);
    CHECK(decoded.date.year == 2026);
    CHECK(decoded.date.month == 12);
    CHECK(decoded.date.day == 19);
    CHECK(decoded.date.wday == 6);
    CHECK(decoded.time.hour == 14);
    CHECK(decoded.time.min == 35);
    CHECK(decoded.time.sec == 42);
    CHECK(decoded.time.hundredths == 25);
    return 1;
}

static int test_generic_seven_item_array_is_not_weekly_schedule(void)
{
    uint8_t buffer[MAX_APDU];
    size_t offset = 0;
    int length = encode_json(
        "{\\"kind\\":\\"array\\",\\"value\\":["
        "{\\"kind\\":\\"unsigned\\",\\"value\\":1},"
        "{\\"kind\\":\\"unsigned\\",\\"value\\":2},"
        "{\\"kind\\":\\"unsigned\\",\\"value\\":3},"
        "{\\"kind\\":\\"unsigned\\",\\"value\\":4},"
        "{\\"kind\\":\\"unsigned\\",\\"value\\":5},"
        "{\\"kind\\":\\"unsigned\\",\\"value\\":6},"
        "{\\"kind\\":\\"unsigned\\",\\"value\\":7}]}",
        buffer, sizeof(buffer));
    size_t index;
    CHECK(length > 0);
    for (index = 0; index < 7u; ++index) {
        BACNET_APPLICATION_DATA_VALUE *decoded = calloc(1u, sizeof(*decoded));
        int consumed;
        CHECK(decoded != NULL);
        consumed = bacapp_decode_application_data(
            buffer + offset, (uint32_t)((size_t)length - offset), decoded);
        CHECK(consumed > 0);
        CHECK(decoded->tag == BACNET_APPLICATION_TAG_UNSIGNED_INT);
        CHECK(decoded->type.Unsigned_Int == index + 1u);
        free(decoded);
        offset += (size_t)consumed;
    }
    CHECK(offset == (size_t)length);
    return 1;
}

static int test_reject_invalid_typed_values(void)
{
    uint8_t buffer[MAX_APDU];
    BACNET_APPLICATION_DATA_VALUE decoded = { 0 };
    int null_length = encode_json(
        "{\\"kind\\":\\"null\\",\\"value\\":null}",
        buffer, sizeof(buffer));
    CHECK(null_length > 0);
    CHECK(bacapp_decode_application_data(
        buffer, (uint32_t)null_length, &decoded) == null_length);
    CHECK(decoded.tag == BACNET_APPLICATION_TAG_NULL);
    CHECK(encode_json(
        "{\\"kind\\":\\"date_time\\",\\"value\\":{"
        "\\"date\\":{\\"year\\":256,\\"month\\":1,\\"day\\":1,\\"weekday\\":1},"
        "\\"time\\":{\\"hour\\":0,\\"minute\\":0,\\"second\\":0,\\"hundredths\\":0}}}",
        buffer, sizeof(buffer)) < 0);
    return 1;
}

int main(void)
{
    int failures = 0;
    failures += !test_rust_encoded_property_passthrough();
    failures += !test_date_time_round_trip();
    failures += !test_generic_seven_item_array_is_not_weekly_schedule();
    failures += !test_reject_invalid_typed_values();
    if (failures) {
        fprintf(stderr, "bacnet_server_value_codec_failures=%d\\n", failures);
        return 1;
    }
    puts("BACnet server generic read-value codec tests passed");
    return 0;
}
