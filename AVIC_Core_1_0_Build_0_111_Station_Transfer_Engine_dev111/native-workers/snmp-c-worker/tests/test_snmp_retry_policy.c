#include "snmp_retry_policy.h"
#include <assert.h>
#include <stdio.h>
int main(void) {
    const avic_snmp_retry_policy p={4u,100u,500u,25u};
    const uint64_t absolute_deadline_ms = 5000u;
    uint32_t delay=99u;
    assert(avic_snmp_retry_plan(&p,1u,1000u,absolute_deadline_ms,1,25u,&delay)==AVIC_SNMP_RETRY_YES&&delay==125u);
    assert(avic_snmp_retry_plan(&p,2u,1000u,absolute_deadline_ms,1,0u,&delay)==AVIC_SNMP_RETRY_YES&&delay==200u);
    assert(avic_snmp_retry_plan(&p,3u,1000u,absolute_deadline_ms,1,0u,&delay)==AVIC_SNMP_RETRY_YES&&delay==400u);
    assert(avic_snmp_retry_plan(&p,4u,1000u,absolute_deadline_ms,1,0u,&delay)==AVIC_SNMP_RETRY_NO&&delay==0u);
    assert(avic_snmp_retry_plan(&p,1u,1000u,absolute_deadline_ms,0,0u,&delay)==AVIC_SNMP_RETRY_NO);
    assert(avic_snmp_retry_plan(&p,1u,4990u,absolute_deadline_ms,1,10u,&delay)==AVIC_SNMP_RETRY_NO);
    assert(avic_snmp_retry_plan(&p,1u,absolute_deadline_ms,absolute_deadline_ms,1,0u,&delay)==AVIC_SNMP_RETRY_NO);
    assert(avic_snmp_retry_plan(&p,1u,1000u,absolute_deadline_ms,1,26u,&delay)==AVIC_SNMP_RETRY_INVALID_ARGUMENT);
    assert(avic_snmp_retry_plan(NULL,1u,1000u,absolute_deadline_ms,1,0u,&delay)==AVIC_SNMP_RETRY_INVALID_ARGUMENT);
    puts("SNMP bounded retry policy tests passed");
    return 0;
}
