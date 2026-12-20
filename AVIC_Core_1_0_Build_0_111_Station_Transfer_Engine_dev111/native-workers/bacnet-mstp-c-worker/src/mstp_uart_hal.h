#ifndef AVIC_MSTP_UART_HAL_H
#define AVIC_MSTP_UART_HAL_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct mstp_uart mstp_uart_t;

typedef enum mstp_uart_status {
    MSTP_UART_OK = 0,
    MSTP_UART_TIMEOUT,
    MSTP_UART_DISCONNECTED,
    MSTP_UART_INVALID_HANDLE,
    MSTP_UART_IO_ERROR,
    MSTP_UART_CONFIG_ERROR,
    MSTP_UART_INVALID_ARGUMENT,
    MSTP_UART_NO_MEMORY
} mstp_uart_status_t;

/*
 * Attach to the serial endpoint inherited from the Rust WorkerSupervisor.
 * This API deliberately has no device-path/open operation.
 *
 * Linux: AVIC_WORKER_SERIAL_FD must be the Supervisor-assigned descriptor 198.
 * Windows: AVIC_WORKER_SERIAL_HANDLE must contain the inherited HANDLE value.
 * On success the HAL owns and closes the child's descriptor/handle.
 */
mstp_uart_status_t mstp_uart_attach_inherited(mstp_uart_t **out_uart);

mstp_uart_status_t mstp_uart_configure(
    mstp_uart_t *uart,
    uint32_t baud_rate,
    uint8_t data_bits,
    uint8_t stop_bits,
    char parity);

mstp_uart_status_t mstp_uart_read_exact_timeout(
    mstp_uart_t *uart,
    uint8_t *buffer,
    size_t length,
    uint32_t timeout_ms,
    size_t *bytes_read);

mstp_uart_status_t mstp_uart_write_all(
    mstp_uart_t *uart,
    const uint8_t *buffer,
    size_t length,
    uint32_t timeout_ms,
    size_t *bytes_written);

/*
 * Wait until the OS serial driver's output queue is empty, bounded by timeout.
 * This is a queue-drain guarantee, not a physical RS-485 DE/RE turnaround
 * guarantee; physical line timing belongs to the later direction-control stage.
 */
mstp_uart_status_t mstp_uart_drain_tx(mstp_uart_t *uart, uint32_t timeout_ms);

void mstp_uart_close(mstp_uart_t *uart);
const char *mstp_uart_status_string(mstp_uart_status_t status);

#ifdef __cplusplus
}
#endif

#endif
