#include "value_codec.h"
#include "bacnet_status_flags.h"
#include "bacnet_server_value_codec.h"

#include "bacnet/bacapp.h"

#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int expect_type(const char *name, const uint8_t *bytes, size_t length,
                       const char *expected_type)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    if (!result) {
        fprintf(stderr, "%s: decoder rejected valid application value\n", name);
        return 0;
    }
    json_t *type = json_object_get(result, "value_type");
    int ok = json_is_string(type) &&
        strcmp(json_string_value(type), expected_type) == 0;
    if (!ok) fprintf(stderr, "%s: unexpected value_type\n", name);
    json_decref(result);
    return ok;
}

static int expect_number(const char *name, const uint8_t *bytes, size_t length,
                         const char *expected_type, double expected_value)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    if (!result) {
        fprintf(stderr, "%s: decoder rejected numeric value\n", name);
        return 0;
    }
    json_t *type = json_object_get(result, "value_type");
    json_t *value = json_object_get(result, "value");
    double actual = json_is_integer(value) ? (double)json_integer_value(value) :
        (json_is_real(value) ? json_real_value(value) : 0.0);
    int ok = json_is_string(type) &&
        strcmp(json_string_value(type), expected_type) == 0 &&
        actual == expected_value;
    if (!ok) fprintf(stderr, "%s: typed numeric value mismatch\n", name);
    json_decref(result);
    return ok;
}

static int expect_boolean(const char *name, const uint8_t *bytes, size_t length,
                           int expected)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    json_t *value = result ? json_object_get(result, "value") : NULL;
    int ok = json_is_boolean(value) &&
        (json_is_true(value) ? 1 : 0) == expected;
    if (!ok) fprintf(stderr, "%s: boolean value mismatch\n", name);
    if (result) json_decref(result);
    return ok;
}

static int expect_text(const char *name, const uint8_t *bytes, size_t length,
                       const char *expected)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    json_t *value = result ? json_object_get(result, "value") : NULL;
    int ok = json_is_string(value) &&
        strcmp(json_string_value(value), expected) == 0;
    if (!ok) fprintf(stderr, "%s: text value mismatch\n", name);
    if (result) json_decref(result);
    return ok;
}

static int expect_character_set(const uint8_t *bytes, size_t length,
                                 json_int_t expected)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    json_t *encoding = result ? json_object_get(result, "character_set") : NULL;
    int ok = json_is_integer(encoding) && json_integer_value(encoding) == expected;
    if (!ok) fprintf(stderr, "character-string: encoding mismatch\n");
    if (result) json_decref(result);
    return ok;
}

static int expect_date(const uint8_t *bytes, size_t length)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    json_t *value = result ? json_object_get(result, "value") : NULL;
    int ok = json_is_object(value) &&
        json_integer_value(json_object_get(value, "year")) == 2026 &&
        json_integer_value(json_object_get(value, "month")) == 12 &&
        json_integer_value(json_object_get(value, "day")) == 2 &&
        json_integer_value(json_object_get(value, "weekday")) == 3;
    if (!ok) fprintf(stderr, "date: decoded fields mismatch\n");
    if (result) json_decref(result);
    return ok;
}

static int expect_time(const uint8_t *bytes, size_t length)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    json_t *value = result ? json_object_get(result, "value") : NULL;
    int ok = json_is_object(value) &&
        json_integer_value(json_object_get(value, "hour")) == 14 &&
        json_integer_value(json_object_get(value, "minute")) == 35 &&
        json_integer_value(json_object_get(value, "second")) == 48 &&
        json_integer_value(json_object_get(value, "hundredths")) == 25;
    if (!ok) fprintf(stderr, "time: decoded fields mismatch\n");
    if (result) json_decref(result);
    return ok;
}

static int expect_object_id(const uint8_t *bytes, size_t length)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    json_t *value = result ? json_object_get(result, "value") : NULL;
    int ok = json_is_object(value) &&
        json_integer_value(json_object_get(value, "object_type")) == 0 &&
        json_integer_value(json_object_get(value, "instance")) == 42;
    if (!ok) fprintf(stderr, "object-id: decoded fields mismatch\n");
    if (result) json_decref(result);
    return ok;
}

static int expect_invalid(const char *name, const uint8_t *bytes, size_t length)
{
    json_t *result = avic_bacnet_decode_application_value(bytes, length);
    if (result) {
        fprintf(stderr, "%s: decoder accepted invalid/unsupported value\n", name);
        json_decref(result);
        return 0;
    }
    return 1;
}

static int expect_ack_match(const char *name, uint32_t expected_object_type,
                            uint32_t expected_object_instance, uint32_t expected_property_id,
                            uint32_t expected_array_index, uint32_t actual_object_type,
                            uint32_t actual_object_instance, uint32_t actual_property_id,
                            uint32_t actual_array_index, int expected)
{
    int actual = avic_bacnet_read_ack_matches(expected_object_type, expected_object_instance,
        expected_property_id, expected_array_index, actual_object_type,
        actual_object_instance, actual_property_id, actual_array_index);
    if (actual != expected) fprintf(stderr, "%s: ReadProperty ACK correlation mismatch\n", name);
    return actual == expected;
}

static int expect_unsigned_sequence(void)
{
    const uint8_t bytes[] = { 0x21, 0x01, 0x21, 0x02 };
    json_t *result = avic_bacnet_decode_application_value_or_sequence(
        bytes, sizeof(bytes));
    int ok = json_is_array(result) && json_array_size(result) == 2u;
    if (ok) {
        json_t *first = json_array_get(result, 0u);
        json_t *second = json_array_get(result, 1u);
        json_t *first_value = json_object_get(first, "value");
        json_t *second_value = json_object_get(second, "value");
        ok = json_is_integer(first_value) && json_integer_value(first_value) == 1
            && json_is_integer(second_value) && json_integer_value(second_value) == 2;
    }
    if (!ok) fprintf(stderr, "application-value-sequence: decoded values mismatch\n");
    if (result) json_decref(result);
    return ok;
}

static int expect_large_character_string(void)
{
    /* Application CharacterString: charset octet + 4000 UTF-8 bytes. */
    uint8_t raw[4005] = { 0x75, 0xfe, 0x0f, 0xa1, 0x00 };
    memset(raw + 5, 'D', 4000u);
    json_t *result = avic_bacnet_decode_application_value(raw, sizeof(raw));
    if (!result) {
        fprintf(stderr, "large-character-string: decoder rejected 4000-byte value\n");
        return 0;
    }
    json_t *value = json_object_get(result, "value");
    const char *decoded = json_is_string(value) ? json_string_value(value) : NULL;
    int ok = decoded && json_string_length(value) == 4000u &&
        memcmp(decoded, "DDDDDDDDDDDDDDDDDDDD", 20u) == 0 &&
        decoded[3999] == 'D';
    if (!ok) fprintf(stderr, "large-character-string: decoded value mismatch\n");
    json_decref(result);
    return ok;
}

static int expect_priority_slot_match(uint32_t object_type,
                                      const char *kind, json_t *requested_value,
                                      const char *slot_type, json_t *slot_value,
                                      int expected)
{
    json_t *requested = json_pack("{s:s,s:O}", "kind", kind, "value", requested_value);
    json_t *slot = json_pack("{s:s,s:O}", "value_type", slot_type, "value", slot_value);
    json_decref(requested_value);
    json_decref(slot_value);
    if (!requested || !slot) {
        if (requested) json_decref(requested);
        if (slot) json_decref(slot);
        return 0;
    }
    int actual = avic_bacnet_priority_slot_matches_write_value(
        object_type, slot, requested);
    json_decref(requested);
    json_decref(slot);
    if (actual != expected) {
        fprintf(stderr, "priority-slot %s: expected %d got %d\n", kind, expected, actual);
        return 0;
    }
    return 1;
}

static int expect_priority_slot_comparisons(void)
{
    int ok = 1;
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "real", json_real(27.5000001), "real", json_real(27.5), 1);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "boolean", json_true(), "boolean", json_true(), 1);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "signed", json_integer(-2), "signed", json_integer(-2), 1);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "unsigned", json_integer(2), "unsigned", json_integer(2), 1);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "enumerated", json_integer(3), "enumerated", json_integer(3), 1);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "null", json_null(), "null", json_null(), 1);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "real", json_real(27.5), "real", json_real(28.0), 0);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "enumerated", json_integer(3), "signed", json_integer(3), 0);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "unsigned", json_integer(3), "enumerated", json_integer(3), 0);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "boolean", json_true(), "boolean", json_false(), 0);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "null", json_null(), "real", json_real(0.0), 0);
    ok &= expect_priority_slot_match(OBJECT_MULTI_STATE_VALUE, "enumerated", json_integer(3), "unsigned", json_integer(3), 1);
    ok &= expect_priority_slot_match(OBJECT_MULTI_STATE_OUTPUT, "enumerated", json_integer(3), "unsigned", json_integer(3), 1);
    ok &= expect_priority_slot_match(OBJECT_ANALOG_OUTPUT, "enumerated", json_integer(3), "unsigned", json_integer(3), 0);
    return ok;
}

static json_t *typed_command(const char *kind, json_t *value)
{
    json_t *command = json_object();
    if (!command || !kind || !value ||
        json_object_set_new(command, "kind", json_string(kind)) != 0 ||
        json_object_set_new(command, "value", value) != 0) {
        if (command) json_decref(command);
        else if (value) json_decref(value);
        return NULL;
    }
    return command;
}

static int expect_multistate_wire_encoding(void)
{
    uint8_t encoded[64];
    json_t *value = typed_command("enumerated", json_integer(2));
    int length;
    if (!value) return 0;
    length = avic_bacnet_server_encode_point_write_value(
        OBJECT_MULTI_STATE_VALUE, PROP_PRESENT_VALUE,
        value, encoded, sizeof(encoded));
    json_decref(value);
    if (length <= 0 ||
        !expect_type("MSV enumerated engineering value encodes as unsigned",
            encoded, (size_t)length, "unsigned")) {
        return 0;
    }

    value = typed_command("enumerated", json_integer(2));
    if (!value) return 0;
    length = avic_bacnet_server_encode_point_write_value(
        OBJECT_ANALOG_OUTPUT, PROP_PRESENT_VALUE,
        value, encoded, sizeof(encoded));
    json_decref(value);
    return length > 0 &&
        expect_type("non-multistate enumerated retains BACnet enumerated tag",
            encoded, (size_t)length, "enumerated");
}

static json_t *typed_unsigned(json_int_t value)
{
    json_t *typed = json_object();
    if (!typed ||
        json_object_set_new(typed, "value_type", json_string("unsigned")) != 0 ||
        json_object_set_new(typed, "value", json_integer(value)) != 0) {
        if (typed) json_decref(typed);
        return NULL;
    }
    return typed;
}

static int expect_multistate_range(const char *name, uint32_t object_type,
                                   const char *kind, json_t *requested,
                                   json_t *number_of_states, int expected)
{
    json_t *command = typed_command(kind, requested);
    if (!command) {
        if (number_of_states) json_decref(number_of_states);
        fprintf(stderr, "%s: unable to build typed command\n", name);
        return 0;
    }
    int actual = avic_bacnet_multistate_present_value_in_range(
        object_type, command, number_of_states);
    json_decref(command);
    if (number_of_states) json_decref(number_of_states);
    if (actual != expected) {
        fprintf(stderr, "%s: expected %d got %d\n", name, expected, actual);
        return 0;
    }
    return 1;
}

static int expect_multistate_present_value_ranges(void)
{
    int ok = 1;
    ok &= expect_multistate_range("mso-state-1", 14u, "enumerated",
        json_integer(1), typed_unsigned(3), 1);
    ok &= expect_multistate_range("msv-upper-bound", 19u, "enumerated",
        json_integer(3), typed_unsigned(3), 1);
    ok &= expect_multistate_range("mso-over-upper-bound", 14u, "enumerated",
        json_integer(4), typed_unsigned(3), 0);
    ok &= expect_multistate_range("msv-zero-is-invalid", 19u, "enumerated",
        json_integer(0), typed_unsigned(3), 0);
    ok &= expect_multistate_range("mso-negative-is-invalid", 14u, "enumerated",
        json_integer(-1), typed_unsigned(3), 0);
    ok &= expect_multistate_range("msv-wrong-application-type", 19u, "real",
        json_real(2.0), typed_unsigned(3), 0);
    ok &= expect_multistate_range("mso-missing-number-of-states", 14u, "enumerated",
        json_integer(2), NULL, 0);
    ok &= expect_multistate_range("msv-zero-number-of-states", 19u, "enumerated",
        json_integer(1), typed_unsigned(0), 0);
    ok &= expect_multistate_range("mso-null-relinquish", 14u, "null",
        json_null(), NULL, 1);
    ok &= expect_multistate_range("msv-null-relinquish", 19u, "null",
        json_null(), NULL, 1);
    ok &= expect_multistate_range("analog-output-unchanged", 1u, "real",
        json_real(0.0), NULL, 1);
    return ok;
}

static int expect_status_flags_decode(void)
{
    json_t *valid = json_pack("{s:s,s:[b,b,b,b]}",
        "value_type", "bit_string", "value", 1, 0, 1, 1);
    json_t *wrong_type = json_pack("{s:s,s:[b,b,b,b]}",
        "value_type", "boolean", "value", 1, 0, 1, 1);
    json_t *wrong_count = json_pack("{s:s,s:[b,b,b]}",
        "value_type", "bit_string", "value", 1, 0, 1);
    uint32_t flags = UINT32_MAX;
    int ok = valid && wrong_type && wrong_count &&
        avic_bacnet_status_flags_decode(valid, &flags) && flags == 0x0du &&
        !avic_bacnet_status_flags_decode(wrong_type, &flags) &&
        !avic_bacnet_status_flags_decode(wrong_count, &flags) &&
        !avic_bacnet_status_flags_decode(valid, NULL);
    if (!ok) fprintf(stderr, "status-flags: strict four-bit decode mismatch\\n");
    if (valid) json_decref(valid);
    if (wrong_type) json_decref(wrong_type);
    if (wrong_count) json_decref(wrong_count);
    return ok;
}

int main(void)
{
    int failures = 0;
    failures += !expect_ack_match("ack_exact_tuple", 0u, 42u, 85u, UINT32_MAX,
        0u, 42u, 85u, UINT32_MAX, 1);
    failures += !expect_ack_match("ack_wrong_object_type", 0u, 42u, 85u, UINT32_MAX,
        1u, 42u, 85u, UINT32_MAX, 0);
    failures += !expect_ack_match("ack_wrong_object_instance", 0u, 42u, 85u, UINT32_MAX,
        0u, 43u, 85u, UINT32_MAX, 0);
    failures += !expect_ack_match("ack_wrong_property", 0u, 42u, 85u, UINT32_MAX,
        0u, 42u, 111u, UINT32_MAX, 0);
    failures += !expect_ack_match("ack_wrong_array_index", 0u, 42u, 85u, UINT32_MAX,
        0u, 42u, 85u, 0u, 0);
    const uint8_t null_value[] = { 0x00 };
    const uint8_t boolean_true[] = { 0x11 };
    const uint8_t unsigned_42[] = { 0x21, 0x2a };
    const uint8_t signed_minus_one[] = { 0x31, 0xff };
    const uint8_t real_23_5[] = { 0x44, 0x41, 0xbc, 0x00, 0x00 };
    const uint8_t double_1_25[] = {
        0x55, 0x08, 0x3f, 0xf4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
    };
    const uint8_t enumerated_7[] = { 0x91, 0x07 };
    const uint8_t character_ok[] = { 0x73, 0x00, 'O', 'K' };
    const uint8_t octets[] = { 0x62, 0xaa, 0xbb };
    const uint8_t bit_string[] = { 0x82, 0x00, 0xa0 };
    const uint8_t truncated_real[] = { 0x44, 0x41, 0xbc };
    const uint8_t trailing_data[] = { 0x11, 0x21, 0x01 };
    const uint8_t date_value[] = { 0xa4, 0x7e, 0x0c, 0x02, 0x03 };
    const uint8_t time_value[] = { 0xb4, 0x0e, 0x23, 0x30, 0x19 };
    const uint8_t object_id[] = { 0xc4, 0x00, 0x00, 0x00, 0x2a };
    const uint8_t unsigned_array[] = { 0x21, 0x01, 0x21, 0x02 };

    failures += !expect_priority_slot_comparisons();
    failures += !expect_status_flags_decode();
    failures += !expect_multistate_wire_encoding();
    failures += !expect_multistate_present_value_ranges();
    failures += !expect_type("null", null_value, sizeof(null_value), "null");
    failures += !expect_type("boolean", boolean_true, sizeof(boolean_true), "boolean");
    failures += !expect_boolean("boolean-value", boolean_true, sizeof(boolean_true), 1);
    failures += !expect_number("unsigned", unsigned_42, sizeof(unsigned_42), "unsigned", 42.0);
    failures += !expect_number("signed", signed_minus_one, sizeof(signed_minus_one), "signed", -1.0);
    failures += !expect_number("real", real_23_5, sizeof(real_23_5), "real", 23.5);
    failures += !expect_number("double", double_1_25, sizeof(double_1_25), "double", 1.25);
    failures += !expect_type("enumerated", enumerated_7, sizeof(enumerated_7), "enumerated");
    failures += !expect_type("character-string", character_ok, sizeof(character_ok), "character_string");
    failures += !expect_large_character_string();
    failures += !expect_text("character-string-content", character_ok, sizeof(character_ok), "OK");
    failures += !expect_character_set(character_ok, sizeof(character_ok), 0);
    failures += !expect_type("octet-string", octets, sizeof(octets), "octet_string");
    failures += !expect_text("octet-string-hex", octets, sizeof(octets), "aabb");
    failures += !expect_type("bit-string", bit_string, sizeof(bit_string), "bit_string");
    failures += !expect_invalid("truncated-real", truncated_real, sizeof(truncated_real));
    failures += !expect_invalid("trailing-data", trailing_data, sizeof(trailing_data));
    failures += !expect_date(date_value, sizeof(date_value));
    failures += !expect_time(time_value, sizeof(time_value));
    failures += !expect_object_id(object_id, sizeof(object_id));
    failures += !expect_unsigned_sequence();
    failures += !expect_invalid("array-as-scalar", unsigned_array, sizeof(unsigned_array));

    if (failures) {
        fprintf(stderr, "bacnet_value_codec_failures=%d\n", failures);
        return 1;
    }
    puts("bacnet_value_codec=passed types=13 malformed_rejected=2 application_sequences=1");
    return 0;
}
