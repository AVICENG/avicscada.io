#ifndef AVIC_BACNET_SERVER_COV_LEASE_CODEC_H
#define AVIC_BACNET_SERVER_COV_LEASE_CODEC_H

#include <stdint.h>
#include <jansson.h>
#include "bacnet/bacdef.h"
#include "bacnet/cov.h"

int avic_bacnet_cov_decode_lease(
    json_t *lease,
    uint32_t local_device_instance,
    BACNET_ADDRESS *destination,
    BACNET_COV_DATA *notification,
    BACNET_PROPERTY_VALUE *property_value,
    int *confirmed,
    uint64_t *delivery_id);

#endif
