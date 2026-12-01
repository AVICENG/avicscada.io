#include "snmp_resolver_guard.h"
#include <string.h>

static int token_equal(const avic_snmp_resolver_token *a,
                       const avic_snmp_resolver_token *b) {
    return a->request_id == b->request_id &&
           a->generation == b->generation &&
           a->epoch == b->epoch &&
           a->absolute_deadline_ms == b->absolute_deadline_ms;
}

void avic_snmp_resolver_guard_init(avic_snmp_resolver_guard *guard,
                                   uint64_t generation, uint64_t epoch) {
    if (!guard) return;
    memset(guard, 0, sizeof(*guard));
    guard->generation = generation;
    guard->epoch = epoch;
    guard->state = AVIC_SNMP_RESOLVER_IDLE;
}

avic_snmp_resolver_status avic_snmp_resolver_begin(
    avic_snmp_resolver_guard *guard, const avic_snmp_resolver_token *token) {
    if (!guard || !token || token->request_id == 0u ||
        token->absolute_deadline_ms == 0u)
        return AVIC_SNMP_RESOLVER_INVALID_ARGUMENT;
    if (guard->state != AVIC_SNMP_RESOLVER_IDLE)
        return AVIC_SNMP_RESOLVER_BUSY;
    if (token->generation != guard->generation || token->epoch != guard->epoch)
        return AVIC_SNMP_RESOLVER_STALE_SCOPE;
    guard->active = *token;
    guard->callback_seen = 0u;
    guard->state = AVIC_SNMP_RESOLVER_PENDING;
    return AVIC_SNMP_RESOLVER_OK;
}

avic_snmp_resolver_status avic_snmp_resolver_fence(
    avic_snmp_resolver_guard *guard, uint64_t generation, uint64_t epoch) {
    if (!guard || generation == 0u || epoch == 0u)
        return AVIC_SNMP_RESOLVER_INVALID_ARGUMENT;
    if (generation == guard->generation && epoch == guard->epoch)
        return AVIC_SNMP_RESOLVER_OK;
    guard->generation = generation;
    guard->epoch = epoch;
    if (guard->state == AVIC_SNMP_RESOLVER_PENDING) {
        guard->state = AVIC_SNMP_RESOLVER_CANCEL_REQUESTED;
        return AVIC_SNMP_RESOLVER_CANCEL_PENDING;
    }
    return AVIC_SNMP_RESOLVER_OK;
}

avic_snmp_resolver_status avic_snmp_resolver_cancel(
    avic_snmp_resolver_guard *guard, uint64_t request_id) {
    if (!guard || request_id == 0u)
        return AVIC_SNMP_RESOLVER_INVALID_ARGUMENT;
    if (guard->state == AVIC_SNMP_RESOLVER_IDLE ||
        guard->active.request_id != request_id)
        return AVIC_SNMP_RESOLVER_NOT_ACTIVE;
    if (guard->state == AVIC_SNMP_RESOLVER_CANCEL_REQUESTED)
        return AVIC_SNMP_RESOLVER_CANCEL_PENDING;
    if (guard->state != AVIC_SNMP_RESOLVER_PENDING)
        return AVIC_SNMP_RESOLVER_NOT_ACTIVE;
    guard->state = AVIC_SNMP_RESOLVER_CANCEL_REQUESTED;
    return AVIC_SNMP_RESOLVER_CANCEL_PENDING;
}

avic_snmp_resolver_status avic_snmp_resolver_complete(
    avic_snmp_resolver_guard *guard, const avic_snmp_resolver_token *token,
    uint64_t now_monotonic_ms) {
    if (!guard || !token || now_monotonic_ms == 0u)
        return AVIC_SNMP_RESOLVER_INVALID_ARGUMENT;
    if (guard->state == AVIC_SNMP_RESOLVER_IDLE ||
        guard->callback_seen || !token_equal(&guard->active, token))
        return AVIC_SNMP_RESOLVER_DUPLICATE_CALLBACK;
    guard->callback_seen = 1u;
    if (guard->state == AVIC_SNMP_RESOLVER_CANCEL_REQUESTED ||
        token->generation != guard->generation || token->epoch != guard->epoch) {
        guard->state = AVIC_SNMP_RESOLVER_CALLBACK_ACCEPTED;
        return AVIC_SNMP_RESOLVER_CANCELLED;
    }
    if (guard->state != AVIC_SNMP_RESOLVER_PENDING) {
        guard->state = AVIC_SNMP_RESOLVER_CALLBACK_ACCEPTED;
        return AVIC_SNMP_RESOLVER_CANCELLED;
    }
    guard->state = AVIC_SNMP_RESOLVER_CALLBACK_ACCEPTED;
    if (now_monotonic_ms >= token->absolute_deadline_ms)
        return AVIC_SNMP_RESOLVER_LATE;
    return AVIC_SNMP_RESOLVER_OK;
}

avic_snmp_resolver_status avic_snmp_resolver_retire(
    avic_snmp_resolver_guard *guard) {
    if (!guard) return AVIC_SNMP_RESOLVER_INVALID_ARGUMENT;
    if (guard->state != AVIC_SNMP_RESOLVER_CALLBACK_ACCEPTED ||
        !guard->callback_seen)
        return AVIC_SNMP_RESOLVER_BUSY;
    memset(&guard->active, 0, sizeof(guard->active));
    guard->callback_seen = 0u;
    guard->state = AVIC_SNMP_RESOLVER_IDLE;
    return AVIC_SNMP_RESOLVER_OK;
}

avic_snmp_resolver_status avic_snmp_resolver_shutdown_quiesced(
    avic_snmp_resolver_guard *guard) {
    if (!guard) return AVIC_SNMP_RESOLVER_INVALID_ARGUMENT;
    /* Caller must destroy the c-ares channel and join the resolver owner first. */
    memset(&guard->active, 0, sizeof(guard->active));
    guard->callback_seen = 0u;
    guard->state = AVIC_SNMP_RESOLVER_IDLE;
    return AVIC_SNMP_RESOLVER_OK;
}
