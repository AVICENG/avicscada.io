#include "snmp_ber.h"
#include <string.h>
#define T_INT 0x02u
#define T_STR 0x04u
#define T_OID 0x06u
#define T_SEQ 0x30u
#define T_GET 0xa0u
#define T_RESPONSE 0xa2u
typedef struct { const uint8_t *p; size_t n,at; } rd;
static int tlv(uint8_t*out,size_t cap,size_t*at,uint8_t tag,const uint8_t*p,size_t n){
 if(*at>=cap||(!p&&n))return 0;
 out[(*at)++]=tag;
 if(n<128u){if(*at>=cap)return 0;
 out[(*at)++]=(uint8_t)n;}
 else{size_t k=0,t=n;while(t){k++;t>>=8;}if(k>4u||cap-*at<k+1u)return 0;
 out[(*at)++]=(uint8_t)(0x80u|k);for(size_t i=k;i;i--)out[(*at)++]=(uint8_t)(n>>((i-1u)*8u));}
 if(cap-*at<n)return 0;
 if(n) { memcpy(out+*at,p,n); }
 *at+=n;
 return 1;
}
static size_t sint(int32_t v,uint8_t b[4]){uint32_t u=(uint32_t)v;b[0]=(uint8_t)(u>>24);b[1]=(uint8_t)(u>>16);b[2]=(uint8_t)(u>>8);b[3]=(uint8_t)u;size_t s=0;while(s<3u&&((b[s]==0u&&(b[s+1u]&128u)==0u)||(b[s]==255u&&(b[s+1u]&128u)!=0u)))s++;memmove(b,b+s,4u-s);return 4u-s;}
static int integer(uint8_t*b,size_t cap,size_t*at,int32_t v){uint8_t x[4];size_t n=sint(v,x);return tlv(b,cap,at,T_INT,x,n);}
static int base128(uint8_t*b,size_t cap,size_t*at,uint32_t v){uint8_t x[5];size_t n=0;x[n++]=(uint8_t)(v&127u);while((v>>=7u)!=0u)x[n++]=(uint8_t)(128u|(v&127u));if(cap-*at<n)return 0;while(n)b[(*at)++]=x[--n];return 1;}
static int oid_encode(const avic_snmp_oid*o,uint8_t*b,size_t cap,size_t*n){if(!o||o->count<2u||o->count>AVIC_SNMP_MAX_OID_ARCS||o->arcs[0]>2u||(o->arcs[0]<2u&&o->arcs[1]>39u))return 0;size_t a=0;uint64_t f=(uint64_t)o->arcs[0]*40u+o->arcs[1];if(f>UINT32_MAX||!base128(b,cap,&a,(uint32_t)f))return 0;for(size_t i=2;i<o->count;i++)if(!base128(b,cap,&a,o->arcs[i]))return 0;*n=a;return 1;}
static int readtlv(rd*r,uint8_t*tag,rd*v){if(r->at>=r->n)return 0;*tag=r->p[r->at++];if(r->at>=r->n)return 0;uint8_t l=r->p[r->at++];size_t n=0;if(!(l&128u))n=l;else{size_t k=l&127u;if(!k||k>4u||r->n-r->at<k||r->p[r->at]==0u)return 0;for(size_t i=0;i<k;i++)n=(n<<8)|r->p[r->at++];if(n<128u)return 0;}if(n>r->n-r->at)return 0;v->p=r->p+r->at;v->n=n;v->at=0;r->at+=n;return 1;}
static int getint(rd r,int32_t*out){if(!r.n||r.n>4u)return 0;if(r.n>1u&&((r.p[0]==0u&&(r.p[1]&128u)==0u)||(r.p[0]==255u&&(r.p[1]&128u)!=0u)))return 0;uint32_t v=(r.p[0]&128u)?UINT32_MAX:0u;for(size_t i=0;i<r.n;i++)v=(v<<8)|r.p[i];*out=(int32_t)v;return 1;}
static int get128(rd*r,uint32_t*out){uint64_t v=0;size_t k=0;uint8_t b;do{if(r->at>=r->n||k++>=5u)return 0;b=r->p[r->at++];if(k==1u&&b==0x80u)return 0;v=(v<<7)|(b&127u);if(v>UINT32_MAX)return 0;}while(b&128u);*out=(uint32_t)v;return 1;}
static int oid_decode(rd r,avic_snmp_oid*o){uint32_t f;if(!get128(&r,&f))return 0;o->arcs[0]=f<40u?0u:(f<80u?1u:2u);o->arcs[1]=f-o->arcs[0]*40u;o->count=2;while(r.at<r.n){if(o->count>=AVIC_SNMP_MAX_OID_ARCS||!get128(&r,&o->arcs[o->count]))return 0;o->count++;}return 1;}
static int sameoid(const avic_snmp_oid*a,const avic_snmp_oid*b){if(a->count!=b->count)return 0;for(size_t i=0;i<a->count;i++)if(a->arcs[i]!=b->arcs[i])return 0;return 1;}
avic_snmp_status avic_snmp_build_get_v2c(const char*c,int32_t id,const avic_snmp_oid*o,uint8_t*out,size_t cap,size_t*written){
 if(!c||!*c||strlen(c)>255u||!o||!out||!written)return AVIC_SNMP_INVALID_ARGUMENT;
 uint8_t ob[512],vb[1024],list[1100],pdu[1200],get[1300],msg[1400],ver[4];size_t on=0,va=0,la=0,pa=0,ga=0,ma=0;
 if(!oid_encode(o,ob,sizeof(ob),&on))return AVIC_SNMP_INVALID_ARGUMENT;
 if(!tlv(vb,sizeof(vb),&va,T_OID,ob,on)||!tlv(vb,sizeof(vb),&va,0x05u,NULL,0)||!tlv(list,sizeof(list),&la,T_SEQ,vb,va)||!integer(pdu,sizeof(pdu),&pa,id)||!integer(pdu,sizeof(pdu),&pa,0)||!integer(pdu,sizeof(pdu),&pa,0)||!tlv(pdu,sizeof(pdu),&pa,T_SEQ,list,la)||!tlv(get,sizeof(get),&ga,T_GET,pdu,pa))return AVIC_SNMP_BUFFER_TOO_SMALL;
 size_t vn=sint(1,ver);
 if(!tlv(msg,sizeof(msg),&ma,T_INT,ver,vn)||!tlv(msg,sizeof(msg),&ma,T_STR,(const uint8_t*)c,strlen(c))||!tlv(msg,sizeof(msg),&ma,T_SEQ,get,ga)||!tlv(out,cap,written,T_SEQ,msg,ma)) return AVIC_SNMP_BUFFER_TOO_SMALL;
 return AVIC_SNMP_OK;
}
avic_snmp_status avic_snmp_decode_response_v2c(const uint8_t*p,size_t n,const char*c,int32_t id,const avic_snmp_oid*expected,avic_snmp_response*out){
 if(!p||!c||!expected||!out)return AVIC_SNMP_INVALID_ARGUMENT;
 rd root={p,n,0},msg,pdu,x,vb,var,ov,val;uint8_t t;int32_t version;
 if(!readtlv(&root,&t,&msg)||t!=T_SEQ||root.at!=root.n||!readtlv(&msg,&t,&x)||t!=T_INT||!getint(x,&version))return AVIC_SNMP_MALFORMED_BER;
 if(version!=1)return AVIC_SNMP_UNSUPPORTED_VERSION;
 if(!readtlv(&msg,&t,&x)||t!=T_STR)return AVIC_SNMP_MALFORMED_BER;
 if(x.n!=strlen(c)||memcmp(x.p,c,x.n))return AVIC_SNMP_COMMUNITY_MISMATCH;
 if(!readtlv(&msg,&t,&pdu)||t!=T_RESPONSE||msg.at!=msg.n||!readtlv(&pdu,&t,&x)||t!=T_INT||!getint(x,&out->request_id))return AVIC_SNMP_MALFORMED_BER;
 if(out->request_id!=id)return AVIC_SNMP_REQUEST_ID_MISMATCH;
 if(!readtlv(&pdu,&t,&x)||t!=T_INT||!getint(x,&out->error_status)||!readtlv(&pdu,&t,&x)||t!=T_INT||!getint(x,&out->error_index))return AVIC_SNMP_MALFORMED_BER;
 if(out->error_status)return AVIC_SNMP_PDU_ERROR;
 if(!readtlv(&pdu,&t,&vb)||t!=T_SEQ||pdu.at!=pdu.n||!readtlv(&vb,&t,&var)||t!=T_SEQ||vb.at!=vb.n||!readtlv(&var,&t,&ov)||t!=T_OID||!oid_decode(ov,&out->oid))return AVIC_SNMP_MALFORMED_BER;
 if(!sameoid(expected,&out->oid))return AVIC_SNMP_OID_MISMATCH;
 if(!readtlv(&var,&out->value_tag,&val)||var.at!=var.n)return AVIC_SNMP_MALFORMED_BER;
 if(val.n>AVIC_SNMP_MAX_VALUE)return AVIC_SNMP_LIMIT_EXCEEDED;
 memcpy(out->value,val.p,val.n);out->value_length=val.n;return AVIC_SNMP_OK;
}
