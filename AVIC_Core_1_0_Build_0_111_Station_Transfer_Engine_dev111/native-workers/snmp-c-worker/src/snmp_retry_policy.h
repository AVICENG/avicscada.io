#ifndef AVIC_SNMP_RETRY_POLICY_H
#define AVIC_SNMP_RETRY_POLICY_H
#include <stdint.h>
typedef struct {
    uint32_t max_attempts;
    uint32_t base_delay_ms;
    uint32_t max_delay_ms;
    uint32_t max_jitter_ms;
} avic_snmp_retry_policy;
typedef enum {
    AVIC_SNMP_RETRY_NO = 0,
    AVIC_SNMP_RETRY_YES,
    AVIC_SNMP_RETRY_INVALID_ARGUMENT
} avic_snmp_retry_decision;
/* Pure planner. Caller supplies monotonic times and unbiased jitter from its approved RNG. */
avic_snmp_retry_decision avic_snmp_retry_plan(
    const avic_snmp_retry_policy *policy,
    uint32_t attempts_completed,
    uint64_t now_monotonic_ms,
    uint64_t absolute_deadline_ms,
    int failure_is_retryable,
    uint32_t jitter_ms,
    uint32_t *delay_ms);
#endif
