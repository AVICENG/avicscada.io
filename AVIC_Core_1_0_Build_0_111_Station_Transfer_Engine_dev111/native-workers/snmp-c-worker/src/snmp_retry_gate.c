#include "snmp_retry_gate.h"

avic_snmp_retry_decision avic_snmp_retry_plan_for_error(
    avic_snmp_error_class error_class,
    const avic_snmp_retry_policy *policy,
    uint32_t attempts_completed,
    uint64_t now_monotonic_ms,
    uint64_t absolute_deadline_ms,
    uint32_t jitter_ms,
    uint32_t *delay_ms) {
    if (delay_ms) {
        *delay_ms = 0u;
    }
    if (!delay_ms ||
        (error_class != AVIC_SNMP_ERROR_NONE &&
         error_class != AVIC_SNMP_ERROR_RETRYABLE &&
         error_class != AVIC_SNMP_ERROR_TERMINAL &&
         error_class != AVIC_SNMP_ERROR_UNKNOWN)) {
        return AVIC_SNMP_RETRY_INVALID_ARGUMENT;
    }

    return avic_snmp_retry_plan(
        policy,
        attempts_completed,
        now_monotonic_ms,
        absolute_deadline_ms,
        error_class == AVIC_SNMP_ERROR_RETRYABLE ? 1 : 0,
        jitter_ms,
        delay_ms);
}
