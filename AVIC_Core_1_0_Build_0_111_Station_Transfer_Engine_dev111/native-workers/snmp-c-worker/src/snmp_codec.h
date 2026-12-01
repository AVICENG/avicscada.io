#ifndef AVIC_SNMP_CODEC_H
#define AVIC_SNMP_CODEC_H
#include <stddef.h>
#include <stdint.h>
#define AVIC_SNMP_MAX_PACKET 65507u
#define AVIC_SNMP_MAX_OID_ARCS 32u
typedef enum {
 AVIC_SNMP_OK=0, AVIC_SNMP_INVALID_ARGUMENT, AVIC_SNMP_TRUNCATED,
 AVIC_SNMP_BAD_BER, AVIC_SNMP_LENGTH_MISMATCH, AVIC_SNMP_UNSUPPORTED_VERSION,
 AVIC_SNMP_BAD_PDU, AVIC_SNMP_BAD_OID, AVIC_SNMP_VALUE_TOO_LARGE,
 AVIC_SNMP_UNSUPPORTED_VALUE
} avic_snmp_status;
typedef struct { const uint8_t *ptr; size_t length; } avic_snmp_slice;
typedef struct {
 int32_t version; int32_t request_id; int32_t error_status; int32_t error_index;
 uint8_t pdu_tag; avic_snmp_slice community; avic_snmp_slice varbind_list;
} avic_snmp_message;
typedef struct { uint32_t arcs[AVIC_SNMP_MAX_OID_ARCS]; size_t count; } avic_snmp_oid;
typedef struct { uint8_t tag; avic_snmp_slice value; } avic_snmp_value;
avic_snmp_status avic_snmp_message_decode(const uint8_t *packet,size_t length,avic_snmp_message *out);
avic_snmp_status avic_snmp_oid_decode(const uint8_t *ber,size_t length,avic_snmp_oid *out);
avic_snmp_status avic_snmp_value_decode(const uint8_t *ber,size_t length,avic_snmp_value *out);
#endif
