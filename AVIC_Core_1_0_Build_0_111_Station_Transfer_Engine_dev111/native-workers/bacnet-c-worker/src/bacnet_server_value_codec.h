#ifndef AVIC_BACNET_SERVER_VALUE_CODEC_H
#define AVIC_BACNET_SERVER_VALUE_CODEC_H

#include <stddef.h>
#include <stdint.h>
#include <jansson.h>

int avic_bacnet_server_encode_read_value(
    const json_t *value, uint8_t *buffer, size_t capacity);

#endif
