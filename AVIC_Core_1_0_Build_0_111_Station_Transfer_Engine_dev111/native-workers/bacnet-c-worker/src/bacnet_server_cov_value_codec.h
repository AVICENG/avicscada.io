#ifndef AVIC_BACNET_SERVER_COV_VALUE_CODEC_H
#define AVIC_BACNET_SERVER_COV_VALUE_CODEC_H

#include <jansson.h>
#include "bacnet/bacdef.h"
#include "bacnet/bacapp.h"

int avic_bacnet_cov_decode_value(
    json_t *source,
    BACNET_APPLICATION_DATA_VALUE *value);

#endif
