#ifndef AVIC_BACNET_SERVER_COV_APDU_H
#define AVIC_BACNET_SERVER_COV_APDU_H

#include <stddef.h>
#include <stdint.h>

#include "bacnet/cov.h"

typedef enum {
    AVIC_BACNET_COV_SUBSCRIBE_OBJECT = 1,
    AVIC_BACNET_COV_SUBSCRIBE_PROPERTY = 2
} avic_bacnet_cov_subscribe_kind_t;

typedef enum {
    AVIC_BACNET_COV_APDU_OK = 0,
    AVIC_BACNET_COV_APDU_INVALID_ARGUMENT,
    AVIC_BACNET_COV_APDU_INVALID_ENCODING,
    AVIC_BACNET_COV_APDU_TRAILING_DATA,
    AVIC_BACNET_COV_APDU_INVALID_PROCESS_ID,
    AVIC_BACNET_COV_APDU_INVALID_OBJECT,
    AVIC_BACNET_COV_APDU_INVALID_LIFETIME,
    AVIC_BACNET_COV_APDU_INVALID_INCREMENT,
    AVIC_BACNET_COV_APDU_INVALID_PROPERTY
} avic_bacnet_cov_apdu_status_t;

typedef struct {
    avic_bacnet_cov_subscribe_kind_t kind;
    uint32_t subscriber_process_id;
    uint16_t object_type;
    uint32_t object_instance;
    uint32_t property_id;
    uint32_t array_index;
    int has_array_index;
    int cancellation;
    int confirmed_notifications;
    uint32_t lifetime_seconds;
    int has_cov_increment;
    float cov_increment;
} avic_bacnet_cov_subscribe_request_t;

/* Decode only the service-request portion, after the four-byte confirmed
 * request header. The caller owns source endpoint and invoke-ID correlation. */
/* Encode a complete COV Notification APDU using the pinned BACnet Stack.
 * confirmed selects ConfirmedCOVNotification (and requires a nonzero invoke ID);
 * otherwise UnconfirmedCOVNotification is emitted. Returns encoded bytes or 0. */
int avic_bacnet_cov_encode_notification(
    uint8_t *apdu,
    size_t apdu_capacity,
    int confirmed,
    uint8_t invoke_id,
    const BACNET_COV_DATA *data);

avic_bacnet_cov_apdu_status_t avic_bacnet_cov_decode_subscribe(
    avic_bacnet_cov_subscribe_kind_t kind,
    const uint8_t *service_request,
    size_t service_length,
    avic_bacnet_cov_subscribe_request_t *request);

#endif
