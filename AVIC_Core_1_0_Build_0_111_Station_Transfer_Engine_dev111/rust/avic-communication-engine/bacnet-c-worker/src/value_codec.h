#ifndef AVIC_BACNET_VALUE_CODEC_H
#define AVIC_BACNET_VALUE_CODEC_H

#include <jansson.h>
#include <stddef.h>
#include <stdint.h>

json_t *avic_bacnet_decode_application_value(const uint8_t *raw, size_t raw_length);

#endif
