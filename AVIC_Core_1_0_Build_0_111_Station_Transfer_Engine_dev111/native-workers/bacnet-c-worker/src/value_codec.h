#ifndef AVIC_BACNET_VALUE_CODEC_H
#define AVIC_BACNET_VALUE_CODEC_H

#include <jansson.h>
#include <stddef.h>
#include <stdint.h>

json_t *avic_bacnet_decode_application_value(const uint8_t *raw, size_t raw_length);
json_t *avic_bacnet_decode_calendar_entry_value(const uint8_t *raw, size_t raw_length);
json_t *avic_bacnet_decode_weekly_schedule_property(const uint8_t *raw, size_t raw_length);
json_t *avic_bacnet_decode_application_value_or_sequence(const uint8_t *raw, size_t raw_length);
/* Convert telemetry value_type/raw_hex into the Rust Station {kind,value} DTO. */
json_t *avic_bacnet_value_codec_to_station_rpc(const json_t *decoded);

/* Correlate a decoded ReadProperty ACK with the exact request tuple. */
int avic_bacnet_priority_slot_matches_write_value(uint32_t object_type,
                                                    const json_t *slot,
                                                    const json_t *requested);

/* Enforce the BACnet Multi-State Present_Value range against remote property 74. */
int avic_bacnet_multistate_present_value_in_range(uint32_t object_type,
                                                    const json_t *write_value,
                                                    const json_t *number_of_states);

int avic_bacnet_read_ack_matches(uint32_t expected_object_type,
                                 uint32_t expected_object_instance,
                                 uint32_t expected_property_id,
                                 uint32_t expected_array_index,
                                 uint32_t actual_object_type,
                                 uint32_t actual_object_instance,
                                 uint32_t actual_property_id,
                                 uint32_t actual_array_index);

#endif
