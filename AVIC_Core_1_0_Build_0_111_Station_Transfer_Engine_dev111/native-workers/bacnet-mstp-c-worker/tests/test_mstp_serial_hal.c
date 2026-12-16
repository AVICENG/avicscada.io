#include "mstp_serial_hal.h"
#include <stdint.h>

int main(void)
{
    avic_mstp_config config = {0};
    size_t count = 99u;
    uint8_t byte = 0u;

    if (avic_mstp_serial_configure_inherited((intptr_t)-1, &config) !=
        AVIC_MSTP_SERIAL_INVALID_ARGUMENT) {
        return 1;
    }
    if (avic_mstp_serial_read((intptr_t)-1, &byte, 1u, &count) !=
        AVIC_MSTP_SERIAL_INVALID_ARGUMENT) {
        return 2;
    }
    if (count != 0u) {
        return 3;
    }
    if (avic_mstp_serial_write((intptr_t)-1, &byte, 1u, &count) !=
        AVIC_MSTP_SERIAL_INVALID_HANDLE) {
        return 4;
    }
    if (avic_mstp_serial_drain((intptr_t)-1) !=
        AVIC_MSTP_SERIAL_INVALID_HANDLE) {
        return 5;
    }
    if (avic_mstp_serial_status_string(AVIC_MSTP_SERIAL_OK)[0] != 'o') {
        return 6;
    }
    return 0;
}
