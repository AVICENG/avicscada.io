#ifndef AVIC_SNMP_BER_H
#define AVIC_SNMP_BER_H
#include <stddef.h>
#include <stdint.h>
#define AVIC_SNMP_MAX_OID_ARCS 64u
#define AVIC_SNMP_MAX_VALUE 4096u
typedef enum { AVIC_SNMP_OK=0, AVIC_SNMP_INVALID_ARGUMENT, AVIC_SNMP_BUFFER_TOO_SMALL, AVIC_SNMP_MALFORMED_BER, AVIC_SNMP_UNSUPPORTED_VERSION, AVIC_SNMP_COMMUNITY_MISMATCH, AVIC_SNMP_REQUEST_ID_MISMATCH, AVIC_SNMP_PDU_ERROR, AVIC_SNMP_OID_MISMATCH, AVIC_SNMP_LIMIT_EXCEEDED } avic_snmp_status;
typedef struct { uint32_t arcs[AVIC_SNMP_MAX_OID_ARCS]; size_t count; } avic_snmp_oid;
typedef struct { int32_t request_id,error_status,error_index; avic_snmp_oid oid; uint8_t value_tag,value[AVIC_SNMP_MAX_VALUE]; size_t value_length; } avic_snmp_response;
avic_snmp_status avic_snmp_build_get_v2c(const char*,int32_t,const avic_snmp_oid*,uint8_t*,size_t,size_t*);
avic_snmp_status avic_snmp_decode_response_v2c(const uint8_t*,size_t,const char*,int32_t,const avic_snmp_oid*,avic_snmp_response*);
#endif
