#ifndef AVIC_MSTP_SERIAL_HAL_H
#define AVIC_MSTP_SERIAL_HAL_H

#include "mstp_config.h"
#include <stddef.h>
#include <stdint.h>

#define AVIC_MSTP_SERIAL_MAX_PORTS 255u

#ifdef __cplusplus
extern "C" {
#endif

typedef enum avic_mstp_serial_status {
    AVIC_MSTP_SERIAL_OK = 0,
    AVIC_MSTP_SERIAL_INVALID_ARGUMENT,
    AVIC_MSTP_SERIAL_INVALID_HANDLE,
    AVIC_MSTP_SERIAL_CONFIG_FAILED,
    AVIC_MSTP_SERIAL_IO_FAILED,
    AVIC_MSTP_SERIAL_UNSUPPORTED_RS485
} avic_mstp_serial_status;

/* Parse a decimal inherited FD/HANDLE and verify it is an open serial character device. */
avic_mstp_serial_status avic_mstp_serial_parse_inherited_handle(
    const char *text, intptr_t *native_handle);
/* Resolve AVIC_WORKER_SERIAL_FD_n / AVIC_WORKER_SERIAL_HANDLE_n. */
avic_mstp_serial_status avic_mstp_serial_parse_inherited_handle_at(
    size_t port_index, intptr_t *native_handle);

/* The handle must be inherited from the Rust Supervisor lease. This API never opens a device. */
avic_mstp_serial_status avic_mstp_serial_configure_inherited(
    intptr_t native_handle, const avic_mstp_config *config);
avic_mstp_serial_status avic_mstp_serial_read(
    intptr_t native_handle, uint8_t *buffer, size_t capacity, size_t *bytes_read);
avic_mstp_serial_status avic_mstp_serial_write(
    intptr_t native_handle, const uint8_t *buffer, size_t length, size_t *bytes_written);
/* Writes a bounded byte span completely and waits for physical TX drain.
 * Protocol framing belongs exclusively to the upstream BACnet Stack. */
#define AVIC_MSTP_SERIAL_MAX_TRANSFER 2048u
avic_mstp_serial_status avic_mstp_serial_write_all(
    intptr_t native_handle, const uint8_t *buffer, size_t length);
avic_mstp_serial_status avic_mstp_serial_drain(intptr_t native_handle);
const char *avic_mstp_serial_status_string(avic_mstp_serial_status status);

#ifdef __cplusplus
}
#endif
#endif
