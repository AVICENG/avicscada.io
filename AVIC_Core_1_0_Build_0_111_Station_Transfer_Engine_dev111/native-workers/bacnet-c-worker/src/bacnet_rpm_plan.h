/* Niagara-compatible BACnet RPM planning primitives.
 * Derived from bacnet-wb.jar BBacnetDiscoverJob.readObjectVals bytecode.
 */
#ifndef AVIC_BACNET_RPM_PLAN_H
#define AVIC_BACNET_RPM_PLAN_H

#include <stdbool.h>
#include <stdint.h>

typedef enum {
    AVIC_BACNET_RPM_INDIVIDUAL_READ_PROPERTY = 0,
    AVIC_BACNET_RPM_SEGMENTED_SINGLE_THEN_GROUPED = 1,
    AVIC_BACNET_RPM_GROUPED = 2
} avic_bacnet_rpm_mode;

typedef struct {
    avic_bacnet_rpm_mode mode;
    uint16_t negotiated_max_apdu;
    uint32_t initial_group_size;
} avic_bacnet_rpm_plan;

/* Niagara: no RPM -> RP; segmented transmit -> first try one RPM; otherwise
 * use groups sized min(localMaxAPDU, remoteMaxAPDU) / 50. */
bool avic_bacnet_rpm_plan_create(
    bool rpm_supported,
    bool segmented_transmit_supported,
    uint32_t local_max_apdu,
    uint32_t remote_max_apdu,
    avic_bacnet_rpm_plan *plan);

/* Niagara halves a failed group while its size is greater than four.
 * A zero return means the next failure must fall back to individual RP. */
uint32_t avic_bacnet_rpm_group_retry_size(uint32_t current_group_size);

#endif
