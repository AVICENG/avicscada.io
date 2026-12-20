#include "bacnet_server_cov_apdu.h"

#include <math.h>
#include <string.h>

#include "bacnet/bacdef.h"
#include "bacnet/bacdevobjpropref.h"

avic_bacnet_cov_apdu_status_t avic_bacnet_cov_decode_subscribe(
    avic_bacnet_cov_subscribe_kind_t kind,
    const uint8_t *service_request,
    size_t service_length,
    avic_bacnet_cov_subscribe_request_t *request)
{
    BACNET_SUBSCRIBE_COV_DATA decoded;
    int consumed;

    if (!service_request || service_length == 0 || !request
        || service_length > UINT_MAX) {
        return AVIC_BACNET_COV_APDU_INVALID_ARGUMENT;
    }
    if (kind != AVIC_BACNET_COV_SUBSCRIBE_OBJECT
        && kind != AVIC_BACNET_COV_SUBSCRIBE_PROPERTY) {
        return AVIC_BACNET_COV_APDU_INVALID_ARGUMENT;
    }

    memset(&decoded, 0, sizeof(decoded));
    memset(request, 0, sizeof(*request));

    if (kind == AVIC_BACNET_COV_SUBSCRIBE_OBJECT) {
        consumed = cov_subscribe_decode_service_request(
            service_request, (unsigned)service_length, &decoded);
    } else {
        consumed = cov_subscribe_property_decode_service_request(
            service_request, (unsigned)service_length, &decoded);
    }
    if (consumed <= 0) {
        return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
    }
    if ((size_t)consumed != service_length) {
        return AVIC_BACNET_COV_APDU_TRAILING_DATA;
    }
    if (decoded.subscriberProcessIdentifier > UINT32_MAX) {
        return AVIC_BACNET_COV_APDU_INVALID_PROCESS_ID;
    }
    if (decoded.monitoredObjectIdentifier.type < 0
        || decoded.monitoredObjectIdentifier.instance > BACNET_MAX_INSTANCE) {
        return AVIC_BACNET_COV_APDU_INVALID_OBJECT;
    }
    if (decoded.lifetime > UINT32_MAX) {
        return AVIC_BACNET_COV_APDU_INVALID_LIFETIME;
    }
    if (decoded.covIncrementPresent
        && (!isfinite(decoded.covIncrement) || decoded.covIncrement < 0.0f)) {
        return AVIC_BACNET_COV_APDU_INVALID_INCREMENT;
    }

    request->kind = kind;
    request->subscriber_process_id = (uint32_t)decoded.subscriberProcessIdentifier;
    request->object_type = (uint16_t)decoded.monitoredObjectIdentifier.type;
    request->object_instance = decoded.monitoredObjectIdentifier.instance;
    request->cancellation = decoded.cancellationRequest ? 1 : 0;
    request->confirmed_notifications =
        decoded.issueConfirmedNotifications ? 1 : 0;
    request->lifetime_seconds = (uint32_t)decoded.lifetime;

    if (kind == AVIC_BACNET_COV_SUBSCRIBE_PROPERTY) {
        if (decoded.monitoredProperty.property_identifier < 0) {
            return AVIC_BACNET_COV_APDU_INVALID_PROPERTY;
        }
        request->property_id =
            (uint32_t)decoded.monitoredProperty.property_identifier;
        request->has_array_index =
            decoded.monitoredProperty.property_array_index != BACNET_ARRAY_ALL;
        if (request->has_array_index) {
            request->array_index =
                (uint32_t)decoded.monitoredProperty.property_array_index;
        }
        request->has_cov_increment = decoded.covIncrementPresent ? 1 : 0;
        request->cov_increment = decoded.covIncrement;
    }

    return AVIC_BACNET_COV_APDU_OK;
}
