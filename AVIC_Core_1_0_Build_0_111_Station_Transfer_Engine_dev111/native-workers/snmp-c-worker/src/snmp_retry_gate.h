#ifndef AVIC_SNMP_RETRY_GATE_H
#define AVIC_SNMP_RETRY_GATE_H

#include "snmp_retry_policy.h"
#include "snmp_udp.h"

/*
 * Mandatory boundary between native socket error classification and retry
 * planning. Callers pass the classifier result, never a caller-selected
 * retryable boolean. Only AVIC_SNMP_ERROR_RETRYABLE can schedule a retry.
 */
avic_snmp_retry_decision avic_snmp_retry_plan_for_error(
    avic_snmp_error_class error_class,
    const avic_snmp_retry_policy *policy,
    uint32_t attempts_completed,
    uint64_t now_monotonic_ms,
    uint64_t absolute_deadline_ms,
    uint32_t jitter_ms,
    uint32_t *delay_ms);

#endif
