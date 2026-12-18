#include "bacnet_rpm_plan.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

/* Interpret input bytes as protocol capability/size combinations. The planner
 * is pure and must reject invalid limits without producing unsafe sizes. */
int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    uint32_t values[2] = { 0u, 0u };
    if (size >= sizeof(values)) {
        memcpy(values, data, sizeof(values));
    } else if (size != 0u) {
        for (size_t i = 0u; i < size; ++i) {
            values[i % 2u] = (values[i % 2u] << 8u) | data[i];
        }
    }

    const bool rpm_supported = size > 0u && (data[0] & 0x01u) != 0u;
    const bool segmented = size > 0u && (data[0] & 0x02u) != 0u;
    avic_bacnet_rpm_plan plan = { 0 };
    (void)avic_bacnet_rpm_plan_create(
        rpm_supported, segmented, values[0], values[1], &plan);

    if (size >= sizeof(uint32_t)) {
        uint32_t retry = 0u;
        memcpy(&retry, data, sizeof(retry));
        (void)avic_bacnet_rpm_group_retry_size(retry);
    }
    return 0;
}
