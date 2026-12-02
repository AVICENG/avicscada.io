#include "snmp_request_ids.h"
#include <assert.h>
#include <limits.h>
#include <stdio.h>
int main(void) {
    avic_snmp_request_id_pool pool;
    int32_t ids[AVIC_SNMP_REQUEST_ID_CAPACITY],id=0;
    size_t i,j;
    avic_snmp_request_id_pool_init(&pool);
    assert(avic_snmp_request_id_allocate(NULL,&id)==AVIC_SNMP_REQUEST_ID_INVALID_ARGUMENT);
    assert(avic_snmp_request_id_allocate(&pool,NULL)==AVIC_SNMP_REQUEST_ID_INVALID_ARGUMENT);
    for(i=0u;i<AVIC_SNMP_REQUEST_ID_CAPACITY;++i) {
        assert(avic_snmp_request_id_allocate(&pool,&ids[i])==AVIC_SNMP_REQUEST_ID_OK);
        assert(ids[i]>0);
        for(j=0u;j<i;++j)assert(ids[i]!=ids[j]);
    }
    assert(avic_snmp_request_id_allocate(&pool,&id)==AVIC_SNMP_REQUEST_ID_CAPACITY_EXHAUSTED);
    assert(avic_snmp_request_id_release(&pool,ids[17])==AVIC_SNMP_REQUEST_ID_OK);
    assert(avic_snmp_request_id_release(&pool,ids[17])==AVIC_SNMP_REQUEST_ID_NOT_ACTIVE);
    assert(avic_snmp_request_id_allocate(&pool,&id)==AVIC_SNMP_REQUEST_ID_OK);
    assert(id!=ids[17]);
    assert(avic_snmp_request_id_release(&pool,id)==AVIC_SNMP_REQUEST_ID_OK);
    for(i=0u;i<AVIC_SNMP_REQUEST_ID_CAPACITY;++i)if(ids[i]!=ids[17])
        assert(avic_snmp_request_id_release(&pool,ids[i])==AVIC_SNMP_REQUEST_ID_OK);
    pool.next_candidate=INT32_MAX;
    assert(avic_snmp_request_id_allocate(&pool,&id)==AVIC_SNMP_REQUEST_ID_OK&&id==INT32_MAX);
    assert(avic_snmp_request_id_release(&pool,INT32_MAX)==AVIC_SNMP_REQUEST_ID_OK);
    assert(avic_snmp_request_id_allocate(&pool,&id)==AVIC_SNMP_REQUEST_ID_OK&&id==1);
    puts("SNMP request-id pool tests passed");
    return 0;
}
