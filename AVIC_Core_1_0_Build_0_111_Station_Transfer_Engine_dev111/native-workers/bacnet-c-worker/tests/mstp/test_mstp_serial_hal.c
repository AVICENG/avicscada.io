#define _XOPEN_SOURCE 600
#define _POSIX_C_SOURCE 200809L
#include "mstp_serial_hal.h"
#include <stdint.h>
#include <stdio.h>
#ifndef _WIN32
#include <fcntl.h>
#endif
#include <stdlib.h>
#ifndef _WIN32
#include <unistd.h>
#endif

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
#ifndef _WIN32
    {
        intptr_t first = -1;
        intptr_t second = -1;
        int first_fd = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC);
        int second_fd = posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC);
        char first_text[32];
        char second_text[32];
        if (first_fd < 0 || second_fd < 0 ||
            grantpt(first_fd) != 0 || unlockpt(first_fd) != 0 ||
            grantpt(second_fd) != 0 || unlockpt(second_fd) != 0) {
            (void)fprintf(stderr, "unable to create PTYs for indexed handle test\n");
            if (first_fd >= 0) (void)close(first_fd);
            if (second_fd >= 0) (void)close(second_fd);
            return __LINE__;
        }
        (void)snprintf(first_text, sizeof(first_text), "%d", first_fd);
        (void)snprintf(second_text, sizeof(second_text), "%d", second_fd);
        if (setenv("AVIC_WORKER_SERIAL_FD_0", first_text, 1) != 0 ||
            setenv("AVIC_WORKER_SERIAL_FD_1", second_text, 1) != 0) {
            (void)close(first_fd);
            (void)close(second_fd);
            return __LINE__;
        }
        CHECK_STATUS("indexed first inherited handle",
            avic_mstp_serial_parse_inherited_handle_at(0u, &first),
            AVIC_MSTP_SERIAL_OK);
        CHECK_STATUS("indexed second inherited handle",
            avic_mstp_serial_parse_inherited_handle_at(1u, &second),
            AVIC_MSTP_SERIAL_OK);
        if (first != (intptr_t)first_fd || second != (intptr_t)second_fd || first == second) {
            (void)fprintf(stderr, "indexed serial descriptors were not resolved independently\n");
            (void)close(first_fd);
            (void)close(second_fd);
            return __LINE__;
        }
        (void)close(first_fd);
        (void)close(second_fd);
    }
#endif
    CHECK_STATUS("serial handle index limit",
        avic_mstp_serial_parse_inherited_handle_at(255u, &parsed_handle),
        AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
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
    CHECK_STATUS("bounded write rejects null buffer",
                 avic_mstp_serial_write_all((intptr_t)-1, NULL, 8u),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("bounded write rejects empty buffer",
                 avic_mstp_serial_write_all((intptr_t)-1, &byte, 0u),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("bounded write rejects oversized buffer",
                 avic_mstp_serial_write_all((intptr_t)-1, &byte,
                     AVIC_MSTP_SERIAL_MAX_TRANSFER + 1u),
                 AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    CHECK_STATUS("bounded write rejects invalid handle",
                 avic_mstp_serial_write_all((intptr_t)-1, &byte, 1u),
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
