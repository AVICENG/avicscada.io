#include "snmp_codec.h"
#include <string.h>
typedef struct { uint8_t tag; const uint8_t *value; size_t length; size_t total; } tlv;
static avic_snmp_status read_tlv(const uint8_t *p,size_t n,tlv *out) {
 size_t len=0, h=2, k;
 if(!p||!out) return AVIC_SNMP_INVALID_ARGUMENT;
 if(n<2) return AVIC_SNMP_TRUNCATED;
 if((p[1]&0x80u)==0) len=p[1];
 else { k=(size_t)(p[1]&0x7fu); if(k==0||k>sizeof(size_t)||n<2+k) return AVIC_SNMP_BAD_BER;
  if(p[2]==0) return AVIC_SNMP_BAD_BER;
  h+=k; for(size_t i=0;i<k;i++){ if(len>(SIZE_MAX>>8)) return AVIC_SNMP_BAD_BER; len=(len<<8)|p[2+i]; }
  if(len<128) return AVIC_SNMP_BAD_BER;
 }
 if(len>n-h) return AVIC_SNMP_TRUNCATED;
 out->tag=p[0]; out->value=p+h; out->length=len; out->total=h+len; return AVIC_SNMP_OK;
}
static avic_snmp_status integer(const tlv *t,int32_t *v) {
 int32_t x=0; if(t->tag!=0x02||t->length==0||t->length>4) return AVIC_SNMP_BAD_BER;
 if(t->length>1 && ((t->value[0]==0 && !(t->value[1]&0x80))||(t->value[0]==0xff && (t->value[1]&0x80)))) return AVIC_SNMP_BAD_BER;
 for(size_t i=0;i<t->length;i++) x=(int32_t)(((uint32_t)x<<8)|t->value[i]);
 if(t->value[0]&0x80u) { unsigned bits=(unsigned)(t->length*8); if(bits<32) x=(int32_t)((uint32_t)x | (~0u<<bits)); }
 *v=x; return AVIC_SNMP_OK;
}
avic_snmp_status avic_snmp_message_decode(const uint8_t *p,size_t n,avic_snmp_message *out) {
 tlv top, ver, comm, pdu, rid, err, idx, list; size_t off=0; avic_snmp_status s;
 if(!p||!out) return AVIC_SNMP_INVALID_ARGUMENT;
 s=read_tlv(p,n,&top); if(s!=AVIC_SNMP_OK) return s;
 if(top.tag!=0x30||top.total!=n) return AVIC_SNMP_LENGTH_MISMATCH;
 s=read_tlv(top.value,top.length,&ver); if(s!=AVIC_SNMP_OK||ver.tag!=0x02) return AVIC_SNMP_BAD_BER;
 s=integer(&ver,&out->version); if(s!=AVIC_SNMP_OK) return s; off=ver.total;
 s=read_tlv(top.value+off,top.length-off,&comm); if(s!=AVIC_SNMP_OK||comm.tag!=0x04) return AVIC_SNMP_BAD_BER;
 out->community.ptr=comm.value; out->community.length=comm.length; off+=comm.total;
 s=read_tlv(top.value+off,top.length-off,&pdu); if(s!=AVIC_SNMP_OK) return s;
 if(pdu.tag!=0xa0 && pdu.tag!=0xa1 && pdu.tag!=0xa2 && pdu.tag!=0xa3 && pdu.tag!=0xa4 && pdu.tag!=0xa5) return AVIC_SNMP_BAD_PDU;
 out->pdu_tag=pdu.tag; off=0;
 s=read_tlv(pdu.value+off,pdu.length-off,&rid); if(s!=AVIC_SNMP_OK) return s;
 s=integer(&rid,&out->request_id); if(s!=AVIC_SNMP_OK) return s; off+=rid.total;
 s=read_tlv(pdu.value+off,pdu.length-off,&err); if(s!=AVIC_SNMP_OK) return s;
 s=integer(&err,&out->error_status); if(s!=AVIC_SNMP_OK) return s; off+=err.total;
 s=read_tlv(pdu.value+off,pdu.length-off,&idx); if(s!=AVIC_SNMP_OK) return s;
 s=integer(&idx,&out->error_index); if(s!=AVIC_SNMP_OK) return s; off+=idx.total;
 s=read_tlv(pdu.value+off,pdu.length-off,&list); if(s!=AVIC_SNMP_OK||list.tag!=0x30||off+list.total!=pdu.length) return AVIC_SNMP_BAD_BER;
 out->varbind_list.ptr=list.value; out->varbind_list.length=list.length; return AVIC_SNMP_OK;
}
avic_snmp_status avic_snmp_oid_decode(const uint8_t *p,size_t n,avic_snmp_oid *out) {
 tlv t; avic_snmp_status s; size_t i=0; uint64_t value=0; int first=1, continuing=0;
 if(!p||!out) return AVIC_SNMP_INVALID_ARGUMENT;
 s=read_tlv(p,n,&t); if(s!=AVIC_SNMP_OK) return s; if(t.tag!=0x06||t.total!=n||t.length==0) return AVIC_SNMP_BAD_OID;
 out->count=0;
 while(i<t.length) { uint8_t b=t.value[i++]; if(!continuing && b==0x80u) return AVIC_SNMP_BAD_OID; if(value>(UINT32_MAX>>7)) return AVIC_SNMP_BAD_OID; value=(value<<7)|(b&0x7fu); continuing=(b&0x80u)!=0;
  if(!(b&0x80u)) { if(first) { uint32_t a=value<40?0u:(value<80?1u:2u); uint32_t second=(uint32_t)(value-(uint64_t)a*40u); out->arcs[out->count++]=a; out->arcs[out->count++]=second; first=0; }
   else { if(out->count>=AVIC_SNMP_MAX_OID_ARCS) return AVIC_SNMP_BAD_OID; out->arcs[out->count++]=(uint32_t)value; } value=0;
  }
 }
 return continuing?AVIC_SNMP_BAD_OID:AVIC_SNMP_OK;
}
avic_snmp_status avic_snmp_value_decode(const uint8_t *p,size_t n,avic_snmp_value *out) {
 tlv t; avic_snmp_status s; if(!out) return AVIC_SNMP_INVALID_ARGUMENT;
 s=read_tlv(p,n,&t); if(s!=AVIC_SNMP_OK) return s; if(t.total!=n) return AVIC_SNMP_LENGTH_MISMATCH;
 switch(t.tag) { case 0x02: case 0x04: case 0x05: case 0x06: case 0x40: case 0x41: case 0x42: case 0x43: case 0x46: case 0x80: case 0x81: case 0x82: break; default:return AVIC_SNMP_UNSUPPORTED_VALUE; }
 out->tag=t.tag; out->value.ptr=t.value; out->value.length=t.length; return AVIC_SNMP_OK;
}
