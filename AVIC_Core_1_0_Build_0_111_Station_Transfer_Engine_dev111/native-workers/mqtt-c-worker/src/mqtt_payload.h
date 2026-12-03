#ifndef AVIC_MQTT_PAYLOAD_H
#define AVIC_MQTT_PAYLOAD_H

#include <jansson.h>
#include <stddef.h>

json_t *avic_mqtt_decode_payload(
    const char *decoder,
    const void *payload,
    size_t payload_length);

#endif
