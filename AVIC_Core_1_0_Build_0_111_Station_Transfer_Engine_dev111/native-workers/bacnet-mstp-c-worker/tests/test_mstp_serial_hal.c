#include "mstp_serial_hal.h"
#include "mstp_frame.h"
#include <stdint.h>
#include <stdio.h>

#define CHECK_STATUS(label, actual, expected) do { \
    avic_mstp_serial_status observed = (actual); \
    if (observed != (expected)) { \
        (void)fprintf(stderr, "%s: expected %d, got %d (%s)\n", \
                      (label), (int)(expected), (int)observed, \
                      avic_mstp_serial_status_string(observed)); \
        return __LINE__; \
    } \
} while (0)

int main(void)
{
    intptr_t parsed_handle = 0;
    size_t count = 99u;
    uint8_t byte = 0u;

    CHECK_STATUS("missing inherited handle",
                 avic_mstp_serial_parse_inherited_handle(NULL, &parsed_handle),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("empty inherited handle",
                 avic_mstp_serial_parse_inherited_handle("", &parsed_handle),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("non-decimal inherited handle",
                 avic_mstp_serial_parse_inherited_handle("12x", &parsed_handle),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("zero inherited handle",
                 avic_mstp_serial_parse_inherited_handle("0", &parsed_handle),
                 AVIC_MSTP_SERIAL_INVALID_HANDLE);
    CHECK_STATUS("invalid inherited handle",
                 avic_mstp_serial_parse_inherited_handle("2147483647", &parsed_handle),
                 AVIC_MSTP_SERIAL_INVALID_HANDLE);
    CHECK_STATUS("null config",
                 avic_mstp_serial_configure_inherited((intptr_t)-1, NULL),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("read invalid handle",
                 avic_mstp_serial_read((intptr_t)-1, &byte, 1u, &count),
                 AVIC_MSTP_SERIAL_INVALID_HANDLE);
    if (count != 0u) {
        (void)fprintf(stderr, "read must clear byte count, got %zu\n", count);
        return __LINE__;
    }
    CHECK_STATUS("write invalid handle",
                 avic_mstp_serial_write((intptr_t)-1, &byte, 1u, &count),
                 AVIC_MSTP_SERIAL_INVALID_HANDLE);
    CHECK_STATUS("frame write rejects null frame",
                 avic_mstp_serial_write_frame((intptr_t)-1, NULL, 8u),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("frame write rejects empty frame",
                 avic_mstp_serial_write_frame((intptr_t)-1, &byte, 0u),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("frame write rejects oversized frame",
                 avic_mstp_serial_write_frame((intptr_t)-1, &byte,
                     AVIC_MSTP_MAX_FRAME_LENGTH + 1u),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("frame write rejects invalid handle",
                 avic_mstp_serial_write_frame((intptr_t)-1, &byte, 1u),
                 AVIC_MSTP_SERIAL_INVALID_HANDLE);
    CHECK_STATUS("drain invalid handle",
                 avic_mstp_serial_drain((intptr_t)-1),
                 AVIC_MSTP_SERIAL_INVALID_HANDLE);
    if (avic_mstp_serial_status_string(AVIC_MSTP_SERIAL_OK)[0] != 'o') {
        (void)fprintf(stderr, "OK status string is invalid\n");
        return __LINE__;
    }
    return 0;
}
