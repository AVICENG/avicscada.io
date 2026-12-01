#include "snmp_codec.h"
#include <assert.h>
#include <stdio.h>
int main(void) {
 const uint8_t oid[]={0x06,0x08,0x2b,0x06,0x01,0x02,0x01,0x01,0x01,0x00};
 avic_snmp_oid decoded;
 assert(avic_snmp_oid_decode(oid,sizeof(oid),&decoded)==AVIC_SNMP_OK);
 assert(decoded.count==9 && decoded.arcs[0]==1 && decoded.arcs[1]==3 && decoded.arcs[2]==6);
 const uint8_t bad_oid[]={0x06,0x02,0x80,0x00};
 assert(avic_snmp_oid_decode(bad_oid,sizeof(bad_oid),&decoded)==AVIC_SNMP_BAD_OID);
 const uint8_t integer[]={0x02,0x01,0x2a};
 avic_snmp_value value;
 assert(avic_snmp_value_decode(integer,sizeof(integer),&value)==AVIC_SNMP_OK && value.tag==0x02 && value.value.ptr[0]==0x2a);
 const uint8_t response[]={0x30,0x18,0x02,0x01,0x01,0x04,0x06,'p','u','b','l','i','c',0xa2,0x0b,0x02,0x01,0x01,0x02,0x01,0x00,0x02,0x01,0x00,0x30,0x00};
 avic_snmp_message msg;
 assert(avic_snmp_message_decode(response,sizeof(response),&msg)==AVIC_SNMP_OK);
 assert(msg.version==1 && msg.pdu_tag==0xa2 && msg.request_id==1 && msg.error_status==0);
 const uint8_t truncated[]={0x30,0x82,0x01};
 assert(avic_snmp_message_decode(truncated,sizeof(truncated),&msg)==AVIC_SNMP_TRUNCATED);
 puts("SNMP BER/OID codec tests passed"); return 0;
}
