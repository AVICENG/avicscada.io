#include "mstp_serial_hal.h"
#include <assert.h>
#include <stdint.h>

int main(void)
{
    avic_mstp_config config = {0};
    size_t count = 99u;
    uint8_t byte = 0u;
    assert(avic_mstp_serial_configure_inherited((intptr_t)-1, &config) ==
           AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    assert(avic_mstp_serial_read((intptr_t)-1, &byte, 1u, &count) ==
           AVIC_MSTP_SERIAL_INVALID_ARGUMENT);
    assert(count == 0u);
    assert(avic_mstp_serial_write((intptr_t)-1, &byte, 1u, &count) ==
           AVIC_MSTP_SERIAL_INVALID_HANDLE);
    assert(avic_mstp_serial_drain((intptr_t)-1) ==
           AVIC_MSTP_SERIAL_INVALID_HANDLE);
    assert(avic_mstp_serial_status_string(AVIC_MSTP_SERIAL_OK)[0] == 'o');
    return 0;
}
