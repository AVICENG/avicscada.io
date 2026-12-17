/* Niagara-compatible BACnet RPM planning primitives.
 * Derived from bacnet-wb.jar BBacnetDiscoverJob.readObjectVals bytecode.
 */
#ifndef AVIC_BACNET_RPM_PLAN_H
#define AVIC_BACNET_RPM_PLAN_H

#include <stdbool.h>
#include <stdint.h>

typedef enum {
    AVIC_BACNET_RPM_INDIVIDUAL_READ_PROPERTY = 0,
    AVIC_BACNET_RPM_UNSEGMENTED_SINGLE_THEN_GROUPED = 1,
    AVIC_BACNET_RPM_GROUPED = 2
} avic_bacnet_rpm_mode;

typedef struct {
    avic_bacnet_rpm_mode mode;
    uint16_t negotiated_max_apdu;
    uint32_t initial_group_size;
} avic_bacnet_rpm_plan;

/* AVIC currently lacks segmented client transmission. When the peer advertises
 * segmented transmit, attempt one unsegmented RPM as a best-effort first shot,
 * then use APDU-sized groups. This is deliberately not labelled as Niagara's
 * segmented first shot. */
bool avic_bacnet_rpm_plan_create(
    bool rpm_supported,
    bool segmented_transmit_supported,
    uint32_t local_max_apdu,
    uint32_t remote_max_apdu,
    avic_bacnet_rpm_plan *plan);

/* Niagara halves a failed group while its size is greater than four.
 * A zero return means the next failure must fall back to individual RP. */
uint32_t avic_bacnet_rpm_group_retry_size(uint32_t current_group_size);

/* Size the next object group from the last successful RPM response.
 * response_bytes includes encoded result overhead; response_value_count counts
 * returned property results; max_value_bytes is the largest property payload.
 * properties_per_object converts the property-result estimate to object count. */
uint32_t avic_bacnet_rpm_adaptive_group_size(
    uint32_t negotiated_max_apdu,
    uint64_t response_bytes,
    uint32_t response_value_count,
    uint32_t max_value_bytes,
    uint32_t properties_per_object,
    uint32_t maximum_group_size);

#endif
