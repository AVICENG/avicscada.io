#ifndef AVIC_MQTT_CONFIG_H
#define AVIC_MQTT_CONFIG_H

#include <jansson.h>
#include <stddef.h>

#define AVIC_MQTT_MAX_BINDINGS 512u
#define AVIC_MQTT_MAX_TOPIC_BYTES 1024u
#define AVIC_MQTT_MAX_POINT_ID_BYTES 128u

int avic_mqtt_topic_filter_valid(const char *filter);
int avic_mqtt_topic_matches(const char *filter, const char *topic);
int avic_mqtt_validate_bindings(const json_t *bindings);

#endif
