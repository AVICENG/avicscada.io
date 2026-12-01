#ifndef AVIC_SNMP_POLL_QUEUE_H
#define AVIC_SNMP_POLL_QUEUE_H
#include "snmp_ber.h"
#include <stddef.h>
#include <stdint.h>
#define AVIC_SNMP_POLL_QUEUE_CAPACITY 64u
#define AVIC_SNMP_POLL_HOST_MAX 253u
#define AVIC_SNMP_CREDENTIAL_PROFILE_MAX 128u
#define AVIC_SNMP_POLL_TIMEOUT_MIN_MS 10u
#define AVIC_SNMP_POLL_TIMEOUT_MAX_MS 60000u
typedef enum { AVIC_SNMP_POLL_QUEUE_OK=0, AVIC_SNMP_POLL_QUEUE_INVALID_ARGUMENT, AVIC_SNMP_POLL_QUEUE_NOT_ACCEPTING, AVIC_SNMP_POLL_QUEUE_FULL, AVIC_SNMP_POLL_QUEUE_EMPTY, AVIC_SNMP_POLL_QUEUE_STALE_SCOPE, AVIC_SNMP_POLL_QUEUE_DUPLICATE_ID, AVIC_SNMP_POLL_QUEUE_BUSY } avic_snmp_poll_queue_status;
/* Credential profile reference only; secret bytes are never stored in a queued request. */
typedef struct { uint64_t operation_id,generation,epoch; char host[AVIC_SNMP_POLL_HOST_MAX+1u]; char credential_profile[AVIC_SNMP_CREDENTIAL_PROFILE_MAX+1u]; uint16_t port; uint32_t timeout_ms; avic_snmp_oid oid; } avic_snmp_poll_request;
typedef struct { avic_snmp_poll_request slots[AVIC_SNMP_POLL_QUEUE_CAPACITY]; size_t head,count; uint64_t generation,epoch; int initialized,accepting; } avic_snmp_poll_queue;
/* Single-owner API; all calls must be serialized by the future transport task. */
avic_snmp_poll_queue_status avic_snmp_poll_queue_init(avic_snmp_poll_queue*,uint64_t,uint64_t);
avic_snmp_poll_queue_status avic_snmp_poll_queue_enqueue(avic_snmp_poll_queue*,const avic_snmp_poll_request*);
avic_snmp_poll_queue_status avic_snmp_poll_queue_pop(avic_snmp_poll_queue*,avic_snmp_poll_request*);
avic_snmp_poll_queue_status avic_snmp_poll_queue_cancel_pending(avic_snmp_poll_queue*);
avic_snmp_poll_queue_status avic_snmp_poll_queue_activate(avic_snmp_poll_queue*,uint64_t,uint64_t);
size_t avic_snmp_poll_queue_count(const avic_snmp_poll_queue*);
#endif
