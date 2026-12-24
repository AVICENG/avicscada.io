#ifndef AVIC_BACNET_CLIENT_COV_REGISTRY_H
#define AVIC_BACNET_CLIENT_COV_REGISTRY_H

#include <stdint.h>
#include "bacnet/bacdef.h"
#include "bacnet/cov.h"

#define AVIC_BACNET_COV_CLIENT_CAPACITY 255u

void avic_bacnet_cov_client_reset(void);

int avic_bacnet_cov_client_settle(
    int simple_ack_received,
    const BACNET_ADDRESS *target,
    uint32_t device_instance,
    uint32_t process_identifier,
    uint32_t object_type,
    uint32_t object_instance,
    int property_subscription,
    uint32_t property_identifier,
    uint32_t array_index,
    int unsubscribe);

int avic_bacnet_cov_client_apply(
    const BACNET_ADDRESS *target,
    uint32_t device_instance,
    uint32_t process_identifier,
    uint32_t object_type,
    uint32_t object_instance,
    int property_subscription,
    uint32_t property_identifier,
    uint32_t array_index,
    int unsubscribe);

int avic_bacnet_cov_client_notification_matches(
    const BACNET_ADDRESS *source,
    const BACNET_COV_DATA *notification);

#endif
