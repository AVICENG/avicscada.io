#include "bacnet_rpm_plan.h"

#include <limits.h>
#include <stddef.h>

bool avic_bacnet_rpm_plan_create(
    bool rpm_supported,
    bool segmented_transmit_supported,
    uint32_t local_max_apdu,
    uint32_t remote_max_apdu,
    avic_bacnet_rpm_plan *plan)
{
    if (!plan || local_max_apdu == 0u || remote_max_apdu == 0u) {
        return false;
    }

    uint32_t negotiated = local_max_apdu < remote_max_apdu
        ? local_max_apdu : remote_max_apdu;
    if (negotiated > UINT16_MAX) {
        negotiated = UINT16_MAX;
    }

    plan->negotiated_max_apdu = (uint16_t)negotiated;
    plan->initial_group_size = 0u;
    if (!rpm_supported) {
        plan->mode = AVIC_BACNET_RPM_INDIVIDUAL_READ_PROPERTY;
        return true;
    }

    uint32_t group_size = negotiated / 50u;
    if (group_size == 0u) {
        group_size = 1u;
    }
    plan->initial_group_size = group_size;
    plan->mode = segmented_transmit_supported
        ? AVIC_BACNET_RPM_SEGMENTED_SINGLE_THEN_GROUPED
        : AVIC_BACNET_RPM_GROUPED;
    return true;
}

uint32_t avic_bacnet_rpm_group_retry_size(uint32_t current_group_size)
{
    return current_group_size > 4u ? current_group_size / 2u : 0u;
}
