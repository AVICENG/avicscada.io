#include "bacnet/bactimevalue.h"
#include "bacnet/bacdcode.h"

#ifdef NDEBUG
#undef NDEBUG
#endif
#include <assert.h>
#include <stdio.h>
#include <string.h>

static void test_character_string_schedule_primitive_round_trip(void)
{
    BACNET_PRIMITIVE_DATA_VALUE source = { 0 };
    BACNET_PRIMITIVE_DATA_VALUE decoded = { 0 };
    BACNET_PRIMITIVE_DATA_VALUE copied = { 0 };
    BACNET_TIME_VALUE time_value = { 0 };
    uint8_t encoded[512] = { 0 };

    source.tag = BACNET_APPLICATION_TAG_CHARACTER_STRING;
    assert(characterstring_init_ansi(
        &source.type.Character_String, "Occupied / Holiday"));
    int encoded_length = bacnet_primitive_value_encode(encoded, &source);
    assert(encoded_length > 0);

    int decoded_length = bacnet_primitive_value_decode(
        encoded, (uint32_t)encoded_length, &decoded);
    assert(decoded_length == encoded_length);
    assert(decoded.tag == BACNET_APPLICATION_TAG_CHARACTER_STRING);
    assert(characterstring_same(
        &source.type.Character_String, &decoded.type.Character_String));
    assert(bacnet_primitive_value_copy(&copied, &decoded));
    assert(bacnet_primitive_value_same(&decoded, &copied));

    time_value.Time.hour = 7;
    time_value.Time.min = 30;
    assert(bacnet_primitive_value_copy(&time_value.Value, &source));
    int time_value_length = bacnet_time_value_encode(encoded, &time_value);
    assert(time_value_length > encoded_length);
    puts("BACnet Schedule CharacterString primitive round-trip passed");
}

int main(void)
{
    test_character_string_schedule_primitive_round_trip();
    return 0;
}
