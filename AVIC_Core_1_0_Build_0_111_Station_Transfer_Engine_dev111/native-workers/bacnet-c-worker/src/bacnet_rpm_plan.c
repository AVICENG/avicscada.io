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
        ? AVIC_BACNET_RPM_SEGMENTED_RESPONSE_SINGLE_THEN_GROUPED
        : AVIC_BACNET_RPM_GROUPED;
    return true;
}

uint32_t avic_bacnet_rpm_group_retry_size(uint32_t current_group_size)
{
    return current_group_size > 4u ? current_group_size / 2u : 0u;
}

uint32_t avic_bacnet_rpm_adaptive_group_size(
    uint32_t negotiated_max_apdu,
    uint64_t response_bytes,
    uint32_t response_value_count,
    uint32_t max_value_bytes,
    uint32_t properties_per_object,
    uint32_t maximum_group_size)
{
    if (negotiated_max_apdu <= 3u || properties_per_object == 0u ||
        maximum_group_size == 0u) {
        return 1u;
    }

    uint64_t average_value_bytes = response_value_count > 0u
        ? response_bytes / response_value_count
            + (response_bytes % response_value_count != 0u)
        : 12u;
    if (average_value_bytes == 0u) average_value_bytes = 1u;

    uint64_t average_object_bytes =
        average_value_bytes > UINT64_MAX / properties_per_object
            ? UINT64_MAX
            : average_value_bytes * properties_per_object;
    uint64_t tripled_average =
        average_object_bytes > UINT64_MAX / 3u
            ? UINT64_MAX
            : average_object_bytes * 3u;
    uint64_t denominator = max_value_bytes > tripled_average
        ? max_value_bytes : tripled_average;
    if (denominator == 0u) return 1u;

    uint64_t available = (uint64_t)negotiated_max_apdu - 3u;
    uint64_t next = available / denominator;
    if (next == 0u) next = 1u;
    if (next > maximum_group_size) next = maximum_group_size;
    return (uint32_t)next;
}
