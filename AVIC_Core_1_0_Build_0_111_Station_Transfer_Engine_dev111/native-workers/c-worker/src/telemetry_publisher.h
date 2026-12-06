#ifndef AVIC_MODBUS_TELEMETRY_PUBLISHER_H
#define AVIC_MODBUS_TELEMETRY_PUBLISHER_H
#include <jansson.h>
#include <stdint.h>
typedef struct avic_modbus_telemetry_publisher avic_modbus_telemetry_publisher;
int avic_modbus_telemetry_publisher_configure(
    avic_modbus_telemetry_publisher **out, json_t *config,
    const char *worker_id, uint64_t generation);
int avic_modbus_telemetry_publish_batch(
    avic_modbus_telemetry_publisher *publisher, uint32_t unit_id,
    uint32_t function, uint32_t start_address, const json_t *values);
int avic_modbus_telemetry_publish_read(
    avic_modbus_telemetry_publisher *publisher, uint32_t unit_id,
    uint32_t function, uint32_t address, const json_t *value);
void avic_modbus_telemetry_publisher_destroy(avic_modbus_telemetry_publisher *publisher);
#endif
