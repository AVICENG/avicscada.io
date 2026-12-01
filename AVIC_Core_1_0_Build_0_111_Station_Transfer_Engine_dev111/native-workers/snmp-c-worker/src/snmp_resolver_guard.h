#ifndef AVIC_SNMP_RESOLVER_GUARD_H
#define AVIC_SNMP_RESOLVER_GUARD_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Single-owner-thread lifecycle guard. No internal locks or callbacks. */
typedef enum {
    AVIC_SNMP_RESOLVER_OK = 0,
    AVIC_SNMP_RESOLVER_INVALID_ARGUMENT,
    AVIC_SNMP_RESOLVER_BUSY,
    AVIC_SNMP_RESOLVER_STALE_SCOPE,
    AVIC_SNMP_RESOLVER_CANCEL_PENDING,
    AVIC_SNMP_RESOLVER_CANCELLED,
    AVIC_SNMP_RESOLVER_LATE,
    AVIC_SNMP_RESOLVER_DUPLICATE_CALLBACK,
    AVIC_SNMP_RESOLVER_NOT_ACTIVE
} avic_snmp_resolver_status;

typedef enum {
    AVIC_SNMP_RESOLVER_IDLE = 0,
    AVIC_SNMP_RESOLVER_PENDING,
    AVIC_SNMP_RESOLVER_CANCEL_REQUESTED,
    AVIC_SNMP_RESOLVER_CALLBACK_ACCEPTED
} avic_snmp_resolver_state;

typedef struct {
    uint64_t request_id;
    uint64_t generation;
    uint64_t epoch;
    uint64_t absolute_deadline_ms;
} avic_snmp_resolver_token;

typedef struct {
    uint64_t generation;
    uint64_t epoch;
    avic_snmp_resolver_state state;
    avic_snmp_resolver_token active;
    uint8_t callback_seen;
} avic_snmp_resolver_guard;

/* Initialize once on the resolver owner thread. */
void avic_snmp_resolver_guard_init(avic_snmp_resolver_guard *guard,
                                   uint64_t generation, uint64_t epoch);

/* Admission is bounded to one outstanding DNS query per guard. */
avic_snmp_resolver_status avic_snmp_resolver_begin(
    avic_snmp_resolver_guard *guard, const avic_snmp_resolver_token *token);

/* Fences old work. Pending work becomes CANCEL_REQUESTED and must drain its callback. */
avic_snmp_resolver_status avic_snmp_resolver_fence(
    avic_snmp_resolver_guard *guard, uint64_t generation, uint64_t epoch);

/* Request cancellation; does not release callback context or make slot reusable. */
avic_snmp_resolver_status avic_snmp_resolver_cancel(
    avic_snmp_resolver_guard *guard, uint64_t request_id);

/* Called only from the c-ares callback on the owner thread. */
avic_snmp_resolver_status avic_snmp_resolver_complete(
    avic_snmp_resolver_guard *guard, const avic_snmp_resolver_token *token,
    uint64_t now_monotonic_ms);

/* Explicitly retire a callback-drained result before admitting another query. */
avic_snmp_resolver_status avic_snmp_resolver_retire(
    avic_snmp_resolver_guard *guard);

/* Use only after c-ares channel destruction and proof that callbacks are quiesced. */
avic_snmp_resolver_status avic_snmp_resolver_shutdown_quiesced(
    avic_snmp_resolver_guard *guard);

#ifdef __cplusplus
}
#endif
#endif
