#include "snmp_ber.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
int main(void){
 avic_snmp_oid oid={{1,3,6,1,2,1,1,3,0},9},wrong={{1,3,6,1,2,1,1,5,0},9};uint8_t req[2048];size_t n=0;
 assert(avic_snmp_build_get_v2c("public",42,&oid,req,sizeof(req),&n)==AVIC_SNMP_OK);assert(n>20&&req[0]==0x30);
 const uint8_t res[]={0x30,0x2d,0x02,0x01,0x01,0x04,0x06,'p','u','b','l','i','c',0xa2,0x20,0x02,0x01,0x2a,0x02,0x01,0x00,0x02,0x01,0x00,0x30,0x15,0x30,0x13,0x06,0x08,0x2b,0x06,0x01,0x02,0x01,0x01,0x03,0x00,0x43,0x07,1,2,3,4,5,6,7};
 avic_snmp_response out;memset(&out,0,sizeof(out));
 assert(avic_snmp_decode_response_v2c(res,sizeof(res),"public",42,&oid,&out)==AVIC_SNMP_OK);
 assert(out.value_tag==0x43&&out.value_length==7);
 assert(avic_snmp_decode_response_v2c(res,sizeof(res),"wrong",42,&oid,&out)==AVIC_SNMP_COMMUNITY_MISMATCH);
 assert(avic_snmp_decode_response_v2c(res,sizeof(res),"public",43,&oid,&out)==AVIC_SNMP_REQUEST_ID_MISMATCH);
 assert(avic_snmp_decode_response_v2c(res,sizeof(res),"public",42,&wrong,&out)==AVIC_SNMP_OID_MISMATCH);
 assert(avic_snmp_decode_response_v2c(res,sizeof(res)-1,"public",42,&oid,&out)==AVIC_SNMP_MALFORMED_BER);
 puts("SNMP BER v2c codec tests passed");return 0;
}
