#ifndef AVIC_MSTP_SERIAL_HAL_H
#define AVIC_MSTP_SERIAL_HAL_H

#include <stddef.h>
#include <stdint.h>

typedef struct avic_mstp_serial {
#ifdef _WIN32
    void *handle;
#else
    int fd;
#endif
    int configured;
    int baud_rate;
    int rts_mode;
} avic_mstp_serial;

/*
 * Adopt only a Supervisor-inherited serial endpoint. The Worker never opens a
 * device path and never owns the serial lease.
 *
 * Linux: AVIC_WORKER_SERIAL_FD (default 198)
 * Windows: AVIC_WORKER_SERIAL_HANDLE (decimal inherited HANDLE)
 *
 * rts_mode: "none", "active_high", "active_low", or "kernel_rs485" (Linux).
 */
int avic_mstp_serial_open(avic_mstp_serial *serial, int baud_rate,
                          const char *rts_mode);
void avic_mstp_serial_close(avic_mstp_serial *serial);

/* One bounded read/write operation. Returns bytes transferred, or -1. */
long avic_mstp_serial_read(avic_mstp_serial *serial, uint8_t *buffer,
                           size_t capacity, int timeout_ms);
long avic_mstp_serial_write(avic_mstp_serial *serial, const uint8_t *buffer,
                            size_t length, int timeout_ms);

/* Write one complete frame, wait for the UART transmit queue to drain,
 * and always restore receive direction. A single monotonic deadline bounds
 * the complete operation. */
int avic_mstp_serial_write_frame(avic_mstp_serial *serial,
                                 const uint8_t *frame, size_t length,
                                 int timeout_ms);

/* Explicit half-duplex direction control; no implicit toggling in read(). */
int avic_mstp_serial_set_tx(avic_mstp_serial *serial, int enabled);
int avic_mstp_serial_flush_rx(avic_mstp_serial *serial);

#endif
