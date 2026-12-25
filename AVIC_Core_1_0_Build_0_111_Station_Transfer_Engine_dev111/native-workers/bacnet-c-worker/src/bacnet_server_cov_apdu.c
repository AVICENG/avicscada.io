#include "bacnet_server_cov_apdu.h"

#include <limits.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

#include "bacnet/bacdef.h"
#include "bacnet/bacdcode.h"
#include "bacnet/bacdevobjpropref.h"

/* BACnet context tags 0..14 use a one-octet tag header. Optional
 * fields must be detected before invoking typed decoders: the stack decoders
 * report a tag mismatch as a negative length, which is not the same as a
 * malformed optional field. */
static int next_is_context_tag(
    const uint8_t *apdu, size_t apdu_size, size_t offset,
    uint8_t tag_number)
{
    uint8_t header;
    if (apdu == NULL || offset >= apdu_size || tag_number >= 15u)
        return 0;
    header = apdu[offset];
    return (header & 0x08u) != 0u && (header >> 4) == tag_number;
}

static avic_bacnet_cov_apdu_status_t validate_cov_integer_widths(
    const uint8_t *apdu,
    size_t apdu_size,
    avic_bacnet_cov_subscribe_kind_t kind,
    int *has_confirmed_notifications,
    int *has_lifetime)
{
    size_t offset = 0;
    if (has_confirmed_notifications) *has_confirmed_notifications = 0;
    if (has_lifetime) *has_lifetime = 0;
    int length;
    BACNET_UNSIGNED_INTEGER unsigned_value = 0;
    BACNET_OBJECT_TYPE object_type = OBJECT_NONE;
    uint32_t object_instance = 0;
    bool confirmed = false;
    float increment = 0.0f;
    struct BACnetPropertyReference property = { 0 };

    length = bacnet_unsigned_context_decode(
        apdu + offset, (uint32_t)(apdu_size - offset), 0, &unsigned_value);
    if (length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
    if ((uint64_t)unsigned_value > UINT32_MAX)
        return AVIC_BACNET_COV_APDU_INVALID_PROCESS_ID;
    offset += (size_t)length;

    length = bacnet_object_id_context_decode(
        apdu + offset, (uint32_t)(apdu_size - offset), 1,
        &object_type, &object_instance);
    if (length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
    offset += (size_t)length;

    if (next_is_context_tag(apdu, apdu_size, offset, 2u)) {
        length = bacnet_boolean_context_decode(
            apdu + offset, (uint32_t)(apdu_size - offset), 2, &confirmed);
        if (length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
        if (has_confirmed_notifications) *has_confirmed_notifications = 1;
        offset += (size_t)length;
    }

    if (next_is_context_tag(apdu, apdu_size, offset, 3u)) {
        length = bacnet_unsigned_context_decode(
            apdu + offset, (uint32_t)(apdu_size - offset), 3, &unsigned_value);
        if (length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
        if ((uint64_t)unsigned_value > UINT32_MAX)
            return AVIC_BACNET_COV_APDU_INVALID_LIFETIME;
        if (has_lifetime) *has_lifetime = 1;
        offset += (size_t)length;
    }

    if (kind == AVIC_BACNET_COV_SUBSCRIBE_PROPERTY) {
        length = bacnet_property_reference_context_decode(
            apdu + offset, (uint32_t)(apdu_size - offset), 4, &property);
        if (length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
        offset += (size_t)length;
        /* covIncrement [5] is OPTIONAL. A missing tag is valid;
         * only invoke the typed decoder when the next tag is actually [5]. */
        if (next_is_context_tag(apdu, apdu_size, offset, 5u)) {
            length = bacnet_real_context_decode(
                apdu + offset, (uint32_t)(apdu_size - offset), 5, &increment);
            if (length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
            offset += (size_t)length;
        }
    }
    (void)object_type;
    (void)object_instance;
    (void)confirmed;
    (void)property;
    (void)increment;
    return offset == apdu_size
        ? AVIC_BACNET_COV_APDU_OK
        : AVIC_BACNET_COV_APDU_TRAILING_DATA;
}

int avic_bacnet_cov_encode_notification(
    uint8_t *apdu,
    size_t apdu_capacity,
    int confirmed,
    uint8_t invoke_id,
    const BACNET_COV_DATA *data)
{
    if (!apdu || !data || apdu_capacity > (size_t)INT_MAX
        || (confirmed != 0 && confirmed != 1)
        || (confirmed && (apdu_capacity <= 4u || invoke_id == 0u))
        || (!confirmed && apdu_capacity <= 2u)) {
        return 0;
    }
    if (confirmed) {
        return ccov_notify_encode_apdu(
            apdu, (unsigned)apdu_capacity, invoke_id, data);
    }
    return ucov_notify_encode_apdu(apdu, (unsigned)apdu_capacity, data);
}

avic_bacnet_cov_apdu_status_t avic_bacnet_cov_decode_subscribe(
    avic_bacnet_cov_subscribe_kind_t kind,
    const uint8_t *service_request,
    size_t service_length,
    avic_bacnet_cov_subscribe_request_t *request)
{
    BACNET_SUBSCRIBE_COV_DATA decoded;
    uint8_t *normalized_request = NULL;
    const uint8_t *decode_request = service_request;
    size_t decode_length = service_length;
    int consumed;
    int has_confirmed_notifications = 0;
    int has_lifetime = 0;

    if (!service_request || service_length == 0 || !request
        || service_length >= UINT_MAX) {
        return AVIC_BACNET_COV_APDU_INVALID_ARGUMENT;
    }
    if (kind != AVIC_BACNET_COV_SUBSCRIBE_OBJECT
        && kind != AVIC_BACNET_COV_SUBSCRIBE_PROPERTY) {
        return AVIC_BACNET_COV_APDU_INVALID_ARGUMENT;
    }

    memset(&decoded, 0, sizeof(decoded));
    memset(request, 0, sizeof(*request));

    {
        avic_bacnet_cov_apdu_status_t width_status =
            validate_cov_integer_widths(service_request, service_length, kind,
                &has_confirmed_notifications, &has_lifetime);
        if (width_status != AVIC_BACNET_COV_APDU_OK) return width_status;
    }

    /* The pinned bacnet-stack Property decoder expects the optional
     * Issue_Confirmed_Notifications [2] field to be present even though
     * BACnet permits it to be omitted. When lifetime [3] is present, insert
     * the canonical FALSE encoding (context tag 2, LVT=0) for that decoder.
     * The original wire request was already fully validated above. */
    if (kind == AVIC_BACNET_COV_SUBSCRIBE_PROPERTY
        && !has_confirmed_notifications && has_lifetime) {
        size_t insertion_offset = 0u;
        int prefix_length;
        BACNET_UNSIGNED_INTEGER subscriber_process_id = 0u;
        BACNET_OBJECT_TYPE object_type = OBJECT_NONE;
        uint32_t object_instance = 0u;

        prefix_length = bacnet_unsigned_context_decode(
            service_request, (uint32_t)service_length, 0,
            &subscriber_process_id);
        if (prefix_length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
        insertion_offset += (size_t)prefix_length;
        prefix_length = bacnet_object_id_context_decode(
            service_request + insertion_offset,
            (uint32_t)(service_length - insertion_offset), 1,
            &object_type, &object_instance);
        if (prefix_length <= 0) return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
        insertion_offset += (size_t)prefix_length;
        if (service_length > UINT_MAX - 2u) {
            return AVIC_BACNET_COV_APDU_INVALID_ARGUMENT;
        }
        normalized_request = (uint8_t *)malloc(service_length + 2u);
        if (normalized_request == NULL) {
            return AVIC_BACNET_COV_APDU_INVALID_ARGUMENT;
        }
        memcpy(normalized_request, service_request, insertion_offset);
        /* BACnet context BOOLEAN uses a one-byte tag header with LVT=1,
         * followed by one contents octet. 0x29 0x00 is FALSE. */
        normalized_request[insertion_offset] = 0x29u;
        normalized_request[insertion_offset + 1u] = 0x00u;
        memcpy(normalized_request + insertion_offset + 2u,
            service_request + insertion_offset,
            service_length - insertion_offset);
        decode_request = normalized_request;
        decode_length = service_length + 2u;
        (void)subscriber_process_id;
        (void)object_type;
        (void)object_instance;
    }

    if (kind == AVIC_BACNET_COV_SUBSCRIBE_OBJECT) {
        consumed = cov_subscribe_decode_service_request(
            decode_request, (unsigned)decode_length, &decoded);
    } else {
        consumed = cov_subscribe_property_decode_service_request(
            decode_request, (unsigned)decode_length, &decoded);
    }
    free(normalized_request);
    if (consumed <= 0) {
        return AVIC_BACNET_COV_APDU_INVALID_ENCODING;
    }
    /* The upstream decoder marks Property cancellation whenever tag [2] is
     * absent. In Niagara-compatible SubscribeCOVProperty handling, omission
     * of tag [2] alone is not cancellation when lifetime tag [3] is present. */
    if (kind == AVIC_BACNET_COV_SUBSCRIBE_PROPERTY) {
        decoded.cancellationRequest =
            !has_confirmed_notifications && !has_lifetime;
    }
    if ((size_t)consumed != decode_length) {
        return AVIC_BACNET_COV_APDU_TRAILING_DATA;
    }
    /* BACNET_SUBSCRIBE_COV_DATA stores Subscriber_Process_Identifier in
     * the BACnet stack's unsigned 32-bit field; the decoder has already
     * rejected malformed/overflowing wire encodings. */
    if (decoded.monitoredObjectIdentifier.type < 0
        || decoded.monitoredObjectIdentifier.instance > BACNET_MAX_INSTANCE) {
        return AVIC_BACNET_COV_APDU_INVALID_OBJECT;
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
