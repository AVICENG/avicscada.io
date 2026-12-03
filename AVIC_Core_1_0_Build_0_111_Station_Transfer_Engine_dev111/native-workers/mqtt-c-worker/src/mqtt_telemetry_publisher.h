#ifndef AVIC_MQTT_TELEMETRY_PUBLISHER_H
#define AVIC_MQTT_TELEMETRY_PUBLISHER_H

#include <jansson.h>
#include <stdint.h>

typedef struct avic_mqtt_telemetry_publisher avic_mqtt_telemetry_publisher;

/* Configure only from the authenticated, post-ActivateBinding Worker config. */
int avic_mqtt_telemetry_publisher_configure(
    avic_mqtt_telemetry_publisher **publisher,
    const json_t *worker_config,
    const char *worker_id,
    uint64_t generation);

/* Build the strict Worker Data Plane v1 JSON payload. Caller owns *out. */
int avic_mqtt_telemetry_build_batch(
    const char *point_id,
    const json_t *typed_value,
    uint64_t sequence,
    json_t **out);

/* 1 = admitted by Runtime; -1 = configured binding delivery failed. */
int avic_mqtt_telemetry_publish(
    avic_mqtt_telemetry_publisher *publisher,
    const char *point_id,
    const json_t *typed_value);

void avic_mqtt_telemetry_publisher_destroy(
    avic_mqtt_telemetry_publisher *publisher);

#endif
