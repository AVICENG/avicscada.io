#include "mqtt_payload.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

int main(void)
{
    json_t *value = avic_mqtt_decode_payload("json-number", "21.75", 5);
    assert(value != NULL);
    assert(json_number_value(json_object_get(value, "value")) == 21.75);
    assert(strcmp(json_string_value(json_object_get(value, "value_type")), "number") == 0);
    json_decref(value);

    value = avic_mqtt_decode_payload("json-boolean", "true", 4);
    assert(value != NULL && json_is_true(json_object_get(value, "value")));
    json_decref(value);

    value = avic_mqtt_decode_payload("json-string", "\"running\"", 9);
    assert(value != NULL && strcmp(json_string_value(json_object_get(value, "value")), "running") == 0);
    json_decref(value);

    assert(avic_mqtt_decode_payload("json-number", "\"21.75\"", 7) == NULL);
    assert(avic_mqtt_decode_payload("json-boolean", "1", 1) == NULL);
    assert(avic_mqtt_decode_payload("json-string", "null", 4) == NULL);
    assert(avic_mqtt_decode_payload("json-number", "NaN", 3) == NULL);
    assert(avic_mqtt_decode_payload("json-number", "21 22", 5) == NULL);
    assert(avic_mqtt_decode_payload("unknown", "1", 1) == NULL);
    assert(avic_mqtt_decode_payload("json-number", "", 0) == NULL);

    puts("mqtt_payload_tests=passed");
    return 0;
}
