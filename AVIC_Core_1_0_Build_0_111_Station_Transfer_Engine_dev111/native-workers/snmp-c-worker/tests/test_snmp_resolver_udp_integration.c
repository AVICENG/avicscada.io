#include "snmp_cares_resolver.h"
#include "snmp_udp.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
typedef struct { struct sockaddr_storage address; ares_socklen_t length; int called; int status; } result_state;
static void on_resolved(void *user, int status, const struct sockaddr *address, ares_socklen_t length) {
    result_state *r=(result_state *)user; r->called++; r->status=status; r->length=length;
    if (address && length>0 && (size_t)length<=sizeof(r->address)) memcpy(&r->address,address,(size_t)length);
}
int main(void) {
    avic_snmp_cares_resolver resolver;
    avic_snmp_udp transport;
    avic_snmp_resolver_token token={1u,31u,41u,UINT64_MAX};
    result_state result;
    int i;
    memset(&result,0,sizeof(result));
    assert(avic_snmp_cares_resolver_init(&resolver,31u,41u)==AVIC_SNMP_CARES_OK);
    assert(avic_snmp_cares_resolver_submit(&resolver,"127.0.0.1",&token,on_resolved,&result)==AVIC_SNMP_CARES_OK);
    for(i=0;i<8 && !result.called;i++)
        assert(avic_snmp_cares_resolver_step(&resolver,25u)==AVIC_SNMP_CARES_OK);
    assert(result.called==1 && result.status==ARES_SUCCESS);
    assert(result.length>0 && result.address.ss_family==AF_INET);
    assert(avic_snmp_cares_resolver_retire(&resolver)==AVIC_SNMP_CARES_OK);
    avic_snmp_udp_init(&transport);
    assert(avic_snmp_udp_open_resolved(&transport,(const struct sockaddr *)&result.address,
             (size_t)result.length,161u,100u)==AVIC_SNMP_UDP_OK);
    assert(avic_snmp_udp_local_port(&transport)!=0u);
    avic_snmp_udp_close(&transport);
    assert(avic_snmp_cares_resolver_destroy(&resolver)==AVIC_SNMP_CARES_OK);
    puts("SNMP c-ares to resolved UDP endpoint integration passed");
    return 0;
}
