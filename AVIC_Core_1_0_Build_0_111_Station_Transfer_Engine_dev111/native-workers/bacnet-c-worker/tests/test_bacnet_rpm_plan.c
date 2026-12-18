#include "bacnet_rpm_plan.h"

#include <stdio.h>

#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "CHECK failed at %s:%d: %s\\n", __FILE__, __LINE__, #condition); \
        return 1; \
    } \
} while (0)

int main(void)
{
    avic_bacnet_rpm_plan plan;

    CHECK(avic_bacnet_rpm_plan_create(false, true, 1476u, 1476u, &plan));
    CHECK(plan.mode == AVIC_BACNET_RPM_INDIVIDUAL_READ_PROPERTY);
    CHECK(plan.initial_group_size == 0u);

    CHECK(avic_bacnet_rpm_plan_create(true, true, 1476u, 1476u, &plan));
    CHECK(plan.mode == AVIC_BACNET_RPM_SEGMENTED_RESPONSE_SINGLE_THEN_GROUPED);
    CHECK(plan.negotiated_max_apdu == 1476u);
    CHECK(plan.initial_group_size == 29u);

    CHECK(avic_bacnet_rpm_plan_create(true, false, 1476u, 480u, &plan));
    CHECK(plan.mode == AVIC_BACNET_RPM_GROUPED);
    CHECK(plan.negotiated_max_apdu == 480u);
    CHECK(plan.initial_group_size == 9u);

    CHECK(avic_bacnet_rpm_group_retry_size(29u) == 14u);
    CHECK(avic_bacnet_rpm_group_retry_size(14u) == 7u);
    CHECK(avic_bacnet_rpm_group_retry_size(7u) == 3u);
    CHECK(avic_bacnet_rpm_group_retry_size(4u) == 0u);
    CHECK(avic_bacnet_rpm_group_retry_size(3u) == 0u);

    /* Niagara sizes the next group from both the largest returned value and
     * three times the observed average payload per object. */
    CHECK(avic_bacnet_rpm_adaptive_group_size(
        1476u, 400u, 20u, 80u, 2u, 4096u) == 12u);
    CHECK(avic_bacnet_rpm_adaptive_group_size(
        1476u, 400u, 20u, 500u, 2u, 4096u) == 2u);
    CHECK(avic_bacnet_rpm_adaptive_group_size(
        480u, 400u, 20u, 80u, 2u, 4096u) == 3u);
    CHECK(avic_bacnet_rpm_adaptive_group_size(
        1476u, 400u, 20u, 80u, 2u, 5u) == 5u);
    CHECK(avic_bacnet_rpm_adaptive_group_size(
        3u, 400u, 20u, 80u, 2u, 4096u) == 1u);

    CHECK(!avic_bacnet_rpm_plan_create(true, true, 0u, 1476u, &plan));
    CHECK(!avic_bacnet_rpm_plan_create(true, true, 1476u, 1476u, NULL));

    puts("BACnet Niagara RPM planning: PASS");
    return 0;
}
