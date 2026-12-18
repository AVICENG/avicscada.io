#include "value_codec.h"

#include <stddef.h>
#include <stdint.h>

/* libFuzzer entry point: exercise both scalar and array-value decoding with
 * arbitrary, truncated, concatenated, and oversized application payloads. */
int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size)
{
    json_t *scalar = avic_bacnet_decode_application_value(data, size);
    if (scalar) {
        json_decref(scalar);
    }

    json_t *sequence =
        avic_bacnet_decode_application_value_or_sequence(data, size);
    if (sequence) {
        json_decref(sequence);
    }
    return 0;
}
