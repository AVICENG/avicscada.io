#include "snmp_retry_policy.h"
static int valid(const avic_snmp_retry_policy *p) {
    return p && p->max_attempts >= 1u && p->max_attempts <= 10u &&
           p->base_delay_ms >= 1u && p->base_delay_ms <= 60000u &&
           p->max_delay_ms >= p->base_delay_ms &&
           p->max_delay_ms <= 60000u && p->max_jitter_ms <= 60000u;
}
avic_snmp_retry_decision avic_snmp_retry_plan(
    const avic_snmp_retry_policy *p, uint32_t attempts_completed,
    uint64_t now_ms, uint64_t deadline_ms, int retryable,
    uint32_t jitter_ms, uint32_t *delay_ms) {
    uint32_t delay, i;
    uint64_t remaining, total;
    if (!valid(p) || !delay_ms || (retryable != 0 && retryable != 1) ||
        jitter_ms > p->max_jitter_ms)
        return AVIC_SNMP_RETRY_INVALID_ARGUMENT;
    *delay_ms = 0u;
    if (!retryable || attempts_completed == 0u ||
        attempts_completed >= p->max_attempts || now_ms >= deadline_ms)
        return AVIC_SNMP_RETRY_NO;
    delay = p->base_delay_ms;
    for (i = 1u; i < attempts_completed && delay < p->max_delay_ms; ++i) {
        if (delay > p->max_delay_ms / 2u) {
            delay = p->max_delay_ms;
            break;
        }
        delay *= 2u;
    }
    if (delay > p->max_delay_ms) delay = p->max_delay_ms;
    total = (uint64_t)delay + jitter_ms;
    remaining = deadline_ms - now_ms;
    if (total >= remaining) return AVIC_SNMP_RETRY_NO;
    *delay_ms = (uint32_t)total;
    return AVIC_SNMP_RETRY_YES;
}
