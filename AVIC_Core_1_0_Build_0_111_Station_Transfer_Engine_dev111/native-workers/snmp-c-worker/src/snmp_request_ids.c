#include "snmp_request_ids.h"
#include <limits.h>
#include <string.h>
static int is_active(const avic_snmp_request_id_pool *pool, int32_t id) {
    size_t i;
    for (i=0u;i<pool->active_count;++i) if(pool->active[i]==id) return 1;
    return 0;
}
void avic_snmp_request_id_pool_init(avic_snmp_request_id_pool *pool) {
    if(!pool)return;
    memset(pool,0,sizeof(*pool));
    pool->next_candidate=1;
}
avic_snmp_request_id_status avic_snmp_request_id_allocate(avic_snmp_request_id_pool *pool,int32_t *request_id) {
    uint32_t attempts;
    int32_t candidate;
    if(!pool||!request_id||pool->next_candidate<1||pool->active_count>AVIC_SNMP_REQUEST_ID_CAPACITY)
        return AVIC_SNMP_REQUEST_ID_INVALID_ARGUMENT;
    if(pool->active_count==AVIC_SNMP_REQUEST_ID_CAPACITY)return AVIC_SNMP_REQUEST_ID_CAPACITY_EXHAUSTED;
    candidate=pool->next_candidate;
    for(attempts=0u;attempts<=AVIC_SNMP_REQUEST_ID_CAPACITY;++attempts) {
        if(!is_active(pool,candidate)) {
            pool->active[pool->active_count++]=candidate;
            pool->next_candidate=candidate==INT32_MAX?1:candidate+1;
            *request_id=candidate;
            return AVIC_SNMP_REQUEST_ID_OK;
        }
        candidate=candidate==INT32_MAX?1:candidate+1;
    }
    return AVIC_SNMP_REQUEST_ID_CAPACITY_EXHAUSTED;
}
avic_snmp_request_id_status avic_snmp_request_id_release(avic_snmp_request_id_pool *pool,int32_t request_id) {
    size_t i;
    if(!pool||request_id<1||pool->active_count>AVIC_SNMP_REQUEST_ID_CAPACITY)
        return AVIC_SNMP_REQUEST_ID_INVALID_ARGUMENT;
    for(i=0u;i<pool->active_count;++i) if(pool->active[i]==request_id) {
        pool->active[i]=pool->active[pool->active_count-1u];
        pool->active[pool->active_count-1u]=0;
        --pool->active_count;
        return AVIC_SNMP_REQUEST_ID_OK;
    }
    return AVIC_SNMP_REQUEST_ID_NOT_ACTIVE;
}
