#include "snmp_retry_gate.h"

#include <assert.h>
#include <stdio.h>

int main(void) {
    const avic_snmp_retry_policy policy = {4u, 100u, 500u, 25u};
    const avic_snmp_error_class denied_classes[] = {
        AVIC_SNMP_ERROR_NONE,
        AVIC_SNMP_ERROR_TERMINAL,
        AVIC_SNMP_ERROR_UNKNOWN
    };
    uint32_t delay = 777u;
    size_t i;

    assert(avic_snmp_retry_plan_for_error(
        AVIC_SNMP_ERROR_RETRYABLE, &policy, 1u, 1000u, 5000u, 25u,
        &delay) == AVIC_SNMP_RETRY_YES);
    assert(delay == 125u);

    for (i = 0u; i < sizeof(denied_classes) / sizeof(denied_classes[0]); ++i) {
        delay = 777u;
        assert(avic_snmp_retry_plan_for_error(
            denied_classes[i], &policy, 1u, 1000u, 5000u, 0u,
            &delay) == AVIC_SNMP_RETRY_NO);
        assert(delay == 0u);
    }

    delay = 777u;
    assert(avic_snmp_retry_plan_for_error(
        (avic_snmp_error_class)99, &policy, 1u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_INVALID_ARGUMENT);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_error(
        AVIC_SNMP_ERROR_RETRYABLE, NULL, 1u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_INVALID_ARGUMENT);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_error(
        AVIC_SNMP_ERROR_RETRYABLE, &policy, 4u, 1000u, 5000u, 0u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    delay = 777u;
    assert(avic_snmp_retry_plan_for_error(
        AVIC_SNMP_ERROR_RETRYABLE, &policy, 1u, 4990u, 5000u, 25u,
        &delay) == AVIC_SNMP_RETRY_NO);
    assert(delay == 0u);

    puts("SNMP retry gate tests passed");
    return 0;
}
