#include "mqtt_config.h"

#include <assert.h>
#include <stdio.h>

static json_t *parse(const char *text)
{
    json_error_t error;
    json_t *value = json_loads(text, JSON_REJECT_DUPLICATES, &error);
    assert(value != NULL);
    return value;
}

static json_t *parse_allow_nul(const char *text)
{
    json_error_t error;
    json_t *value = json_loads(text, JSON_REJECT_DUPLICATES | JSON_ALLOW_NUL, &error);
    if (!value) fprintf(stderr, "JSON fixture parse failed: %s (line %d, column %d)\\n",
                        error.text, error.line, error.column);
    assert(value != NULL);
    return value;
}

int main(void)
{
    assert(avic_mqtt_topic_filter_valid("plant/ahu/temperature"));
    assert(avic_mqtt_topic_filter_valid("plant/+/temperature"));
    assert(avic_mqtt_topic_filter_valid("plant/#"));
    assert(avic_mqtt_topic_filter_valid("plant/ahu/#"));
    assert(!avic_mqtt_topic_filter_valid("plant/#/temperature"));
    assert(!avic_mqtt_topic_filter_valid("plant+ /temperature"));
    assert(avic_mqtt_topic_filter_valid("plant//temperature"));
    assert(avic_mqtt_topic_filter_valid("/plant/temperature"));
    assert(avic_mqtt_topic_filter_valid("plant/temperature/"));

    assert(avic_mqtt_topic_matches("plant/+/temperature", "plant/ahu/temperature"));
    assert(avic_mqtt_topic_matches("plant/#", "plant/ahu/temperature"));
    assert(avic_mqtt_topic_matches("plant/#", "plant"));
    assert(!avic_mqtt_topic_matches("plant/+/temperature", "plant/ahu/room/temperature"));
    assert(!avic_mqtt_topic_matches("#", "$SYS/broker/uptime"));
    assert(avic_mqtt_topic_matches("$SYS/#", "$SYS/broker/uptime"));

    json_t *valid = parse("[{\"point_id\":\"ahu.temp\",\"topic\":\"plant/ahu/temp\",\"qos\":1,\"decoder\":\"json-number\"}]");
    assert(avic_mqtt_validate_bindings(valid));
    json_decref(valid);

    json_t *duplicate_point = parse("[{\"point_id\":\"p1\",\"topic\":\"a/1\",\"qos\":0,\"decoder\":\"json-number\"},{\"point_id\":\"p1\",\"topic\":\"a/2\",\"qos\":1,\"decoder\":\"json-number\"}]");
    assert(!avic_mqtt_validate_bindings(duplicate_point));
    json_decref(duplicate_point);

    json_t *duplicate_topic = parse("[{\"point_id\":\"p1\",\"topic\":\"a/1\",\"qos\":0,\"decoder\":\"json-number\"},{\"point_id\":\"p2\",\"topic\":\"a/1\",\"qos\":1,\"decoder\":\"json-number\"}]");
    assert(!avic_mqtt_validate_bindings(duplicate_topic));
    json_decref(duplicate_topic);

    json_t *unknown_key = parse("[{\"point_id\":\"p1\",\"topic\":\"a/1\",\"qos\":0,\"decoder\":\"json-number\",\"write\":true}]");
    assert(!avic_mqtt_validate_bindings(unknown_key));
    json_decref(unknown_key);

    json_t *embedded_nul_point = parse_allow_nul("[{\"point_id\":\"p\\u0000x\",\"topic\":\"a/1\",\"qos\":0,\"decoder\":\"json-number\"}]");
    assert(!avic_mqtt_validate_bindings(embedded_nul_point));
    json_decref(embedded_nul_point);

    json_t *embedded_nul_topic = parse_allow_nul("[{\"point_id\":\"p1\",\"topic\":\"a/\\u0000x\",\"qos\":0,\"decoder\":\"json-number\"}]");
    assert(!avic_mqtt_validate_bindings(embedded_nul_topic));
    json_decref(embedded_nul_topic);

    json_t *missing_decoder = parse("[{\"point_id\":\"p1\",\"topic\":\"a/1\",\"qos\":0}]");
    assert(!avic_mqtt_validate_bindings(missing_decoder));
    json_decref(missing_decoder);

    json_t *unsupported_decoder = parse("[{\"point_id\":\"p1\",\"topic\":\"a/1\",\"qos\":0,\"decoder\":\"raw-text\"}]");
    assert(!avic_mqtt_validate_bindings(unsupported_decoder));
    json_decref(unsupported_decoder);

    puts("mqtt_config_tests=passed");
    return 0;
}
