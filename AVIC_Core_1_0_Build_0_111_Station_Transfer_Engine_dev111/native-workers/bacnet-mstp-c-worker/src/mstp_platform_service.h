#ifndef AVIC_MSTP_PLATFORM_SERVICE_H
#define AVIC_MSTP_PLATFORM_SERVICE_H

#include "mstp_config.h"
#include "mstp_frame.h"
#include "mstp_rx_parser.h"
#include "mstp_serial_hal.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define AVIC_MSTP_PLATFORM_RX_CHUNK 256u

typedef enum avic_mstp_platform_state {
    AVIC_MSTP_PLATFORM_STOPPED = 0,
    AVIC_MSTP_PLATFORM_RUNNING,
    AVIC_MSTP_PLATFORM_FAULTED
} avic_mstp_platform_state;

typedef struct avic_mstp_platform_io {
    avic_mstp_serial_status (*configure)(intptr_t handle, const avic_mstp_config *config);
    avic_mstp_serial_status (*read)(intptr_t handle, uint8_t *buffer, size_t capacity, size_t *bytes_read);
    avic_mstp_serial_status (*send_frame)(intptr_t handle, const uint8_t *frame, size_t length);
} avic_mstp_platform_io;

typedef void (*avic_mstp_platform_frame_callback)(
    uint64_t generation, const avic_mstp_frame *frame, void *context);

typedef struct avic_mstp_platform_service {
    avic_mstp_platform_state state;
    intptr_t inherited_handle;
    uint64_t generation;
    avic_mstp_config config;
    avic_mstp_rx_parser rx;
    avic_mstp_platform_io io;
    avic_mstp_platform_frame_callback frame_callback;
    void *callback_context;
    uint64_t rx_bytes;
    uint64_t tx_frames;
    uint64_t io_errors;
} avic_mstp_platform_service;

/* Production IO uses the inherited-handle serial HAL. Tests may inject a deterministic IO. */
void avic_mstp_platform_service_init(
    avic_mstp_platform_service *service,
    const avic_mstp_platform_io *io,
    avic_mstp_platform_frame_callback callback,
    void *callback_context);

/* The caller must supply a live Supervisor lease handle and non-zero generation.
 * This service configures but never opens, duplicates, or closes the handle. */
avic_mstp_serial_status avic_mstp_platform_service_start(
    avic_mstp_platform_service *service, intptr_t inherited_handle,
    uint64_t generation, const avic_mstp_config *config);

/* Same-port setting changes are applied in place. A port identity change requires stop/start. */
avic_mstp_serial_status avic_mstp_platform_service_reconfigure(
    avic_mstp_platform_service *service, uint64_t generation,
    const avic_mstp_config *config);

/* Sends one complete, validated MS/TP wire frame through the leased handle. */
avic_mstp_serial_status avic_mstp_platform_service_send_frame(
    avic_mstp_platform_service *service, uint64_t generation,
    const uint8_t *frame, size_t frame_length);

/* One bounded non-blocking read/pump. Returns bytes consumed, zero if no bytes were ready. */
avic_mstp_serial_status avic_mstp_platform_service_poll_rx(
    avic_mstp_platform_service *service, uint64_t generation,
    size_t *bytes_consumed);

/* Stops callbacks and invalidates the session. It deliberately does not close the Supervisor handle. */
avic_mstp_serial_status avic_mstp_platform_service_stop(
    avic_mstp_platform_service *service, uint64_t generation);

#ifdef __cplusplus
}
#endif
#endif
