#include "snmp_poll_queue.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
static avic_snmp_poll_request make_request(uint64_t id){avic_snmp_poll_request r;memset(&r,0,sizeof(r));r.operation_id=id;r.generation=1;r.epoch=1;(void)snprintf(r.host,sizeof(r.host),"%s","192.0.2.10");(void)snprintf(r.credential_profile,sizeof(r.credential_profile),"%s","snmp-profile-main");r.port=161;r.timeout_ms=1000;r.oid.count=4;r.oid.arcs[0]=1;r.oid.arcs[1]=3;r.oid.arcs[2]=6;r.oid.arcs[3]=1;return r;}
int main(void){
 avic_snmp_poll_queue q; avic_snmp_poll_request in,out; size_t i;
 assert(avic_snmp_poll_queue_init(&q,1,1)==AVIC_SNMP_POLL_QUEUE_OK);
 in=make_request(1); assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_OK);
 assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_DUPLICATE_ID);
 in=make_request(2); assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_OK);
 assert(avic_snmp_poll_queue_pop(&q,&out)==AVIC_SNMP_POLL_QUEUE_OK && out.operation_id==1);
 assert(avic_snmp_poll_queue_pop(&q,&out)==AVIC_SNMP_POLL_QUEUE_OK && out.operation_id==2);
 assert(avic_snmp_poll_queue_pop(&q,&out)==AVIC_SNMP_POLL_QUEUE_EMPTY);
 for(i=0;i<AVIC_SNMP_POLL_QUEUE_CAPACITY;++i){in=make_request(i+10);assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_OK);}
 in=make_request(999); assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_FULL);
 assert(avic_snmp_poll_queue_cancel_pending(&q)==AVIC_SNMP_POLL_QUEUE_OK);
 assert(avic_snmp_poll_queue_count(&q)==0);
 assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_NOT_ACCEPTING);
 assert(avic_snmp_poll_queue_activate(&q,2,2)==AVIC_SNMP_POLL_QUEUE_OK);
 in=make_request(1000); assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_STALE_SCOPE);
 in.generation=2;in.epoch=2;assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_OK);
 assert(avic_snmp_poll_queue_activate(&q,3,3)==AVIC_SNMP_POLL_QUEUE_BUSY);
 in=make_request(1001);in.generation=2;in.epoch=2;in.timeout_ms=AVIC_SNMP_POLL_TIMEOUT_MAX_MS+1u;
 assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_INVALID_ARGUMENT);
 in=make_request(1002);in.generation=2;in.epoch=2;in.host[0]='\n';
 assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_INVALID_ARGUMENT);
 in=make_request(1003);in.generation=2;in.epoch=2;in.oid.arcs[0]=3;
 assert(avic_snmp_poll_queue_enqueue(&q,&in)==AVIC_SNMP_POLL_QUEUE_INVALID_ARGUMENT);
 assert(avic_snmp_poll_queue_cancel_pending(&q)==AVIC_SNMP_POLL_QUEUE_OK);
 assert(avic_snmp_poll_queue_activate(&q,2,3)==AVIC_SNMP_POLL_QUEUE_STALE_SCOPE);
 puts("SNMP bounded poll queue tests passed"); return 0;
}
