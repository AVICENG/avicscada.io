#ifndef AVIC_BACNET_AVAQ_CONTRACT_V1_H
#define AVIC_BACNET_AVAQ_CONTRACT_V1_H

#include <stdint.h>
#include <stddef.h>
#include <jansson.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_BACNET_AVAQ_ID_MAX 128u
#define AVIC_BACNET_AVAQ_ENCODING_MAX 128u

typedef struct avic_bacnet_avaq_read_request {
    char station_id[AVIC_BACNET_AVAQ_ID_MAX + 1u];
    char artifact_id[AVIC_BACNET_AVAQ_ID_MAX + 1u];
    char worker_id[AVIC_BACNET_AVAQ_ID_MAX + 1u];
    char driver_instance_id[AVIC_BACNET_AVAQ_ID_MAX + 1u];
    char worker_session_id[AVIC_BACNET_AVAQ_ID_MAX + 1u];
    char task_id[AVIC_BACNET_AVAQ_ID_MAX + 1u];
    uint64_t generation, worker_epoch, dispatch_sequence, correlation_id;
    uint64_t issued_at_ns, deadline_ns;
    uint32_t timeout_ms;
    uint32_t device_instance, object_instance, property_id;
    uint16_t object_type;
    uint32_t array_index;
    int has_array_index;
    char point_id[AVIC_BACNET_AVAQ_ID_MAX + 1u];
    char value_encoding[AVIC_BACNET_AVAQ_ENCODING_MAX + 1u];
} avic_bacnet_avaq_read_request;

/* Strictly decode the Rust avic.worker.acquisition v1 BACnet/IP JSON payload.
 * Unknown fields, wrong transport/operation tags, invalid identity/fences,
 * out-of-range BACnet values and malformed point bindings are rejected. */
int avic_bacnet_avaq_decode_read_request(
    const uint8_t *payload, size_t payload_length,
    avic_bacnet_avaq_read_request *request);

/* Build a Rust-compatible typed ReadResult payload for one BACnet point. */
json_t *avic_bacnet_avaq_build_read_result(
    const avic_bacnet_avaq_read_request *request,
    const json_t *typed_value, const char *quality,
    uint64_t completed_at_ns, const char *diagnostic_code);

#ifdef __cplusplus
}
#endif
#endif
