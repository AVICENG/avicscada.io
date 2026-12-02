#ifndef AVIC_SNMP_REQUEST_IDS_H
#define AVIC_SNMP_REQUEST_IDS_H
#include <stddef.h>
#include <stdint.h>
#define AVIC_SNMP_REQUEST_ID_CAPACITY 256u
typedef enum { AVIC_SNMP_REQUEST_ID_OK=0, AVIC_SNMP_REQUEST_ID_INVALID_ARGUMENT, AVIC_SNMP_REQUEST_ID_CAPACITY_EXHAUSTED, AVIC_SNMP_REQUEST_ID_NOT_ACTIVE } avic_snmp_request_id_status;
typedef struct { int32_t active[AVIC_SNMP_REQUEST_ID_CAPACITY]; size_t active_count; int32_t next_candidate; } avic_snmp_request_id_pool;
/* Single-owner task-thread API: no internal locks or cross-thread calls. */
void avic_snmp_request_id_pool_init(avic_snmp_request_id_pool *pool);
avic_snmp_request_id_status avic_snmp_request_id_allocate(avic_snmp_request_id_pool *pool, int32_t *request_id);
avic_snmp_request_id_status avic_snmp_request_id_release(avic_snmp_request_id_pool *pool, int32_t request_id);
#endif
