#include "bacnet_schedule_wire.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <string.h>

static size_t append_day_boolean(uint8_t *raw, size_t offset, uint8_t hour, int value)
{
    raw[offset++] = 0x0eu; /* opening context tag 0: day-schedule */
    raw[offset++] = 0xb4u; /* application TIME, four octets */
    raw[offset++] = hour;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = value ? 0x11u : 0x10u; /* application BOOLEAN */
    raw[offset++] = 0x0fu; /* closing context tag 0 */
    return offset;
}

static size_t append_day_string(uint8_t *raw, size_t offset)
{
    raw[offset++] = 0x0eu;
    raw[offset++] = 0xb4u;
    raw[offset++] = 9u;
    raw[offset++] = 30u;
    raw[offset++] = 0u;
    raw[offset++] = 0u;
    raw[offset++] = 0x73u; /* application CHARACTER_STRING, 3 payload octets */
    raw[offset++] = 0u; /* ANSI X3.4 character set */
    raw[offset++] = (uint8_t)'O';
    raw[offset++] = (uint8_t)'N';
    raw[offset++] = 0x0fu;
    return offset;
}

static void test_seven_day_boolean_schedule(void)
{
    uint8_t raw[7u * 8u];
    size_t length = 0u;
    for (uint8_t day = 0u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(6u + day), 1);

    json_t *decoded = avic_bacnet_decode_weekly_schedule(raw, length);
    assert(decoded);
    assert(json_integer_value(json_object_get(decoded, "day_count")) == 7);
    assert(json_integer_value(json_object_get(decoded, "time_value_count")) == 7);
    assert(strcmp(json_string_value(json_object_get(decoded, "value_type")),
        "boolean") == 0);
    json_t *days = json_object_get(decoded, "days");
    assert(json_is_array(days) && json_array_size(days) == 7);
    json_t *monday_values = json_object_get(json_array_get(days, 0), "time_values");
    assert(json_is_array(monday_values) && json_array_size(monday_values) == 1);
    json_t *entry = json_array_get(monday_values, 0);
    json_t *time = json_object_get(entry, "time");
    assert(json_integer_value(json_object_get(time, "hour")) == 6);
    json_t *typed = json_object_get(entry, "typed_value");
    assert(strcmp(json_string_value(json_object_get(typed, "value_type")),
        "boolean") == 0);
    assert(json_is_true(json_object_get(typed, "value")));
    json_decref(decoded);
}

static void test_string_schedule_values(void)
{
    uint8_t raw[7u * 11u];
    size_t length = 0u;
    for (size_t day = 0u; day < 7u; ++day)
        length = append_day_string(raw, length);

    json_t *decoded = avic_bacnet_decode_weekly_schedule(raw, length);
    assert(decoded);
    assert(strcmp(json_string_value(json_object_get(decoded, "value_type")),
        "character_string") == 0);
    json_t *entry = json_array_get(
        json_object_get(json_array_get(json_object_get(decoded, "days"), 0),
            "time_values"), 0);
    json_t *typed = json_object_get(entry, "typed_value");
    assert(strcmp(json_string_value(json_object_get(typed, "value")),
        "ON") == 0);
    json_decref(decoded);
}

static void test_rejects_malformed_and_mixed_schedule(void)
{
    uint8_t raw[96];
    size_t length = 0u;
    for (uint8_t day = 0u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(7u + day), 1);
    assert(avic_bacnet_decode_weekly_schedule(raw, length - 1u) == NULL);

    length = 0u;
    for (uint8_t day = 0u; day < 7u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(7u + day), 1);
    raw[6] = 0x21u; /* unsigned application value on first day */
    assert(avic_bacnet_decode_weekly_schedule(raw, length) == NULL);

    length = 0u;
    for (uint8_t day = 0u; day < 6u; ++day)
        length = append_day_boolean(raw, length, (uint8_t)(7u + day), 1);
    assert(avic_bacnet_decode_weekly_schedule(raw, length) == NULL);
}

int main(void)
{
    test_seven_day_boolean_schedule();
    test_string_schedule_values();
    test_rejects_malformed_and_mixed_schedule();
    puts("BACnet Weekly_Schedule wire decoder tests passed");
    return 0;
}
